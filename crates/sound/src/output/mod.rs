//! Which output device Sonora plays on, and what the stream on it runs at. Every engine mixes into
//! one stream on the chosen device, or on the system's default when none is chosen or the chosen
//! one is not connected. A device picked in settings is opened first, with `open`; only once it
//! opens does `choose_device` make it the one to play on, and the engines are restarted onto it.
//!
//! The stream lives here too: one shared cpal stream on that device, every engine's `Output` on
//! it, and the watch that has them reopen when the device changes.
//!
//! A device that would not open is remembered, so it is not tried again until it is chosen again
//! or leaves the system and comes back. Opening one can take CoreAudio ten seconds to give up on.
//! A device the system no longer lists is gone, which is not a failure: the default plays in its
//! place without trying it, and it is played on again once it is back.
//!
//! On Linux cpal plays through PulseAudio when a server answers, PipeWire's `pipewire-pulse`
//! included, and ALSA otherwise. A sound server offers its own outputs, and a sound card's own
//! ALSA device can still be picked to play past it.
//!
//! On macOS every device is listed a second time under "Direct to hardware", where playing on it
//! takes it from every other app with CoreAudio's hog mode, as a sound card's own ALSA device
//! does on Linux. A direct device can also run at the rate of each track that plays. The hold
//! belongs to `Hold`, not to a stream, so the stream reopening at a track's rate never lets the
//! device go.
//!
//! Windows lists every device a second time under "Direct to hardware" too. Playing on one opens
//! it in WASAPI's exclusive mode, through Sonora's own stream in `output_wasapi`, since cpal only
//! opens shared ones. There the stream is the hold: it reopens at each track's rate, and another
//! app can take the device in between. A device another app plays on cannot be taken, so the
//! stream opens shared on it instead and `hold_failure` says why.

#[cfg(target_os = "linux")]
mod output_alsa;
mod output_hog;
#[cfg(target_os = "linux")]
mod output_host;
mod output_rate;
#[cfg(windows)]
mod output_wasapi;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait as _, HostTrait as _};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Source};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

use crate::audio::{self, Chain};
use output_hog::Hog;
#[cfg(target_os = "linux")]
use output_host::host;

/// The buffer asked of the device, in frames at 48 kHz, as far as the device allows it, when
/// none is chosen in settings. About 43 ms, so the audio thread rides out a busy system.
/// `rate_scale` stretches it for faster devices so it lasts as long.
const BUFFER_FRAMES: u32 = 2048;

/// The buffers, in frames at 48 kHz, that can be chosen in settings. Below the sound server's
/// quantum the device underruns, and above it every pause and seek is heard late. `rate_scale`
/// stretches them for faster devices.
const BUFFERS: [u32; 6] = [128, 256, 512, 1024, 2048, 4096];

/// The rate `BUFFER_FRAMES` and `BUFFERS` are counted at.
const BUFFER_BASE_RATE: u32 = 48_000;

/// How often to check a running stream or one without device events. This also limits how
/// often a burst of events can trigger checks.
const DEVICE_POLL: Duration = Duration::from_millis(500);

/// How often a paused stream is checked. Starting to play checks it first, and announced changes
/// wake the watch at once.
const IDLE_POLL: Duration = Duration::from_secs(5);

/// How often a paused stream is checked while the sound server's events wake the watch for every
/// change of its sinks, cards and default.
#[cfg(target_os = "linux")]
const HEARD_POLL: Duration = Duration::from_secs(60);

/// How long a stream that has to reopen waits for the one it replaces to close, which the engines
/// retire on their own thread. A device opened exclusively, such as a sound card's own, is busy
/// until then.
const RELEASE_WAIT: Duration = Duration::from_secs(3);

/// How often `wait_until_released` looks again.
const RELEASE_POLL: Duration = Duration::from_millis(20);

/// How many of the stream's buffers a resting stream plays out before it pauses. PulseAudio
/// double-buffers and the sound server adds a quantum on top, so this covers both.
const DRAIN_BUFFERS: u32 = 4;

/// How long a stream that plays through AVFoundation takes at most to play out what it holds.
/// cpal keeps the device's latency plus a margin queued and grows that after underruns, up to a
/// second.
const SPATIAL_DRAIN: Duration = Duration::from_secs(1);

/// The device stream every output in the process mixes into.
/// It runs at the rate the device runs at and closes when the last output on it drops.
static ACTIVE_DEVICE: Mutex<Weak<Device>> = Mutex::new(Weak::new());

/// What the stream is called on a sound server, which volume mixers list under Sonora.
static STREAM_NAME: Mutex<Option<String>> = Mutex::new(None);

/// Held while a stream is renamed, so renames take turns and the last one applies the newest name.
static RENAMING: Mutex<()> = Mutex::new(());

/// Mutex that is held while a device is being opened.
static DEVICE_OPEN: Mutex<()> = Mutex::new(());

/// The device held for direct output, if any. It is its own lock, taken before `DEVICE_SELECTION`
/// and never inside it, since taking a device from the system can take a moment.
static HOLD: Mutex<Hold> = Mutex::new(Hold::new());

/// Taken while the hold is being changed, which can take a while, so changes take turns.
static SYNCING: Mutex<()> = Mutex::new(());

/// What macOS and Windows put before the id of a device that is played on directly, so the same
/// device can be chosen shared and direct. Linux needs none, since a sound card's own device has
/// an id of its own.
const DIRECT: &str = "direct:";

/// Whether every device is listed a second time with the `DIRECT` marker.
const DIRECT_COPIES: bool = cfg!(any(target_os = "macos", windows));

/// How long a device that is in use is tried again before it is opened shared, since a stream of
/// Sonora's own on it may still be closing.
#[cfg(windows)]
const EXCLUSIVE_WAIT: Duration = Duration::from_secs(1);

/// Which device was chosen in settings, and which devices would not open.
static DEVICE_SELECTION: Mutex<DeviceSelection> = Mutex::new(DeviceSelection::new());

/// Triggers watchers whenever a stream opens or closes, or the sound server says something new of
/// the sink it plays on, so a settings page can read `active_device_info` again.
static DEVICE_CHANGES: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::Sender::new(()));

/// Wakes every stream's watch before its poll is up, for something it should look at now.
static NUDGE: Nudge = Nudge::new();

/// An output device the system offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceOption {
    /// cpal's id for the device, which is what `choose_device` takes and what settings store.
    pub id: String,

    /// The name the system shows for the device in full.
    pub name: String,

    /// The sound card the device belongs to, when the system names devices "card, device" as
    /// ALSA does, so a card's many devices can be shown together.
    pub card: Option<String>,

    /// The name without its card, which tells the device apart among its card's devices. It is
    /// the whole name when there is no card.
    pub label: String,

    /// What else the system says about the device beyond its name, such as which outputs an
    /// ALSA device drives. It comes from the system untranslated.
    pub detail: Option<String>,

    /// Whether it is the system's default output right now. No device in the list is when the
    /// default is not a device of its own, as on ALSA, where it is left out of the list.
    pub system: bool,

    /// Whether it is played on directly, for bit-perfect output: a sound card's own device,
    /// opened past the sound server, or on macOS and Windows a device's second listing, which
    /// Sonora takes from every other app with hog mode or WASAPI's exclusive mode. Nothing else
    /// can play on it while Sonora holds it, and on Linux it does not open while the server does.
    pub direct: bool,

    /// What the sound server says of the sink, for one of its own outputs.
    pub sink: Option<Sink>,
}

/// An output as device rules know it: its key, from `output_key`, and its name when it was seen,
/// so a rule for an output that is not connected can still be shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputId {
    pub id: String,
    pub name: String,
}

/// One port of a sound server's sink, such as headphones or speakers on one card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    /// The server's name for it, which `output_key` keys it by.
    pub id: String,
    /// What the user knows it as.
    pub name: String,
    /// Whether something is plugged into it. Only false when the server knows it is not.
    pub available: bool,
}

/// What a sound server says of one of its sinks: its ports, the one that plays, and the format
/// it runs at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    pub ports: Vec<Port>,
    /// Where the port that plays is in `ports`, or `None` when the sink has no ports.
    pub active: Option<usize>,
    /// The format the server runs the sink at, when it says. The server converts a stream at
    /// another rate to it.
    pub format: Option<Format>,
}

/// A rate, a channel count and a sample format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
    pub sample: Sample,
}

/// How each sample is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Integer(u8),
    Float(u8),
    /// A format without a plain bit depth, such as a-law.
    Other,
}

/// A device that would not open, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub id: String,
    pub error: String,
    /// Whether it is the chosen device, which gave way to the system's default, rather than the
    /// default itself, which leaves nothing playing.
    pub saved: bool,
}

/// How a program that plays on its own, such as Soloist, is pointed at one of Sonora's devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// A sound server's sink by name, which a PulseAudio client takes from `PULSE_SINK`.
    Sink(String),
    /// A Core Audio device UID on macOS or a WASAPI endpoint id on Windows.
    Device(String),
}

/// A desktop sound server, which ALSA reaches only through the plugin its package installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Server {
    PipeWire,
    PulseAudio,
}

/// The device Sonora holds when a direct device is chosen, and why a hold or a rate went wrong. The
/// hold is the chosen device's, never the system default's, which can change under it. Only macOS
/// holds a device apart from its stream. On Windows the exclusive stream holds it, and `taken`
/// says why the last one would not open.
struct Hold {
    /// The chosen device while Sonora has it to itself.
    hog: Option<Hog>,
    /// Why the chosen device could not be taken the last time it was tried.
    taken: Option<String>,
    /// Why the held device could not be set to a rate the last time it was tried.
    rate: Option<String>,
}

impl Hold {
    const fn new() -> Self {
        Self {
            hog: None,
            taken: None,
            rate: None,
        }
    }

    /// The process's one hold, locked.
    fn lock() -> MutexGuard<'static, Self> {
        HOLD.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Which device and rate were chosen in settings, which devices would not open, and whether
/// anything plays at all. One lock covers them, so a new choice and the failures it clears change
/// together.
struct DeviceSelection {
    /// The chosen device's cpal id, or `None` to follow the system's default.
    chosen: Option<String>,
    /// The rate to open a device at when it offers it, or `None` for the rate it runs at.
    rate: Option<u32>,
    /// Whether a direct device follows the rate of each track.
    match_rate: bool,
    /// The rate the playing track asked the direct device for, or `None` before one has.
    track_rate: Option<u32>,
    /// The buffer to ask a device for, in frames, or `None` for `BUFFER_FRAMES` scaled to the
    /// device's rate.
    buffer: Option<u32>,
    /// The devices that would not open, most recent last.
    failed: Vec<Failure>,
    /// Whether the last attempt to get a stream to play on failed, so nothing is heard: every
    /// device to try would not open, or there was none.
    failing: bool,
}

impl DeviceSelection {
    const fn new() -> Self {
        Self {
            chosen: None,
            rate: None,
            match_rate: false,
            track_rate: None,
            buffer: None,
            failed: Vec::new(),
            failing: false,
        }
    }

    /// The process's one selection, locked.
    fn lock() -> MutexGuard<'static, Self> {
        DEVICE_SELECTION
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Chooses `id`, or the system's default when `None`, and forgets every failure, so every
    /// device is tried afresh.
    fn choose(&mut self, id: Option<String>) {
        self.chosen = id;
        self.track_rate = None;
        self.failed.clear();
        self.failing = false;
    }

    /// The chosen device's cpal id, without the marker a macOS or Windows device carries when it
    /// is played on directly.
    fn chosen_plain(&self) -> Option<&str> {
        self.chosen.as_deref().map(plain)
    }

    /// The rate to open a device at when it offers it: the one the playing track plays best at
    /// while following tracks, otherwise the one chosen in settings, or `None` for the rate a
    /// device runs at.
    fn wanted_rate(&self) -> Option<u32> {
        match self.match_rate {
            true => self.track_rate.or(self.rate),
            false => self.rate,
        }
    }

    /// Check if the device with `id` has failed to open.
    fn has_failed(&self, id: &str) -> bool {
        self.failed.iter().any(|failure| failure.id == id)
    }

    /// Records that the device with `id` would not open, replacing any earlier failure of it.
    /// Returns whether that changed anything, which the same failure again does not.
    fn record_failure(&mut self, id: &str, error: &anyhow::Error) -> bool {
        let failure = Failure {
            id: id.to_owned(),
            error: format!("{error:#}"),
            saved: self.chosen_plain() == Some(id),
        };
        let changed = self.failed.last() != Some(&failure);
        self.clear_failure(id);
        self.failed.push(failure);
        changed
    }

    /// Records whether the last attempt to get a stream to play on failed, returning whether
    /// that changed.
    fn set_failing(&mut self, failing: bool) -> bool {
        std::mem::replace(&mut self.failing, failing) != failing
    }

    /// Forgets any failure recorded for the device with `id`, as once it has opened.
    fn clear_failure(&mut self, id: &str) {
        self.failed.retain(|failure| failure.id != id);
    }

    /// The last failure recorded, if any.
    fn latest_failure(&self) -> Option<&Failure> {
        self.failed.last()
    }

    /// The ids of the devices that have failed to open.
    fn failed_ids(&self) -> Vec<String> {
        self.failed
            .iter()
            .map(|failure| failure.id.clone())
            .collect()
    }

    /// Forgets the failures of the devices in `gone`.
    fn forget(&mut self, gone: &[String]) {
        self.failed.retain(|failure| !gone.contains(&failure.id));
    }
}

/// A stream opened on a device picked in settings, before the engines move onto it. It stays
/// open while this is held, so the engines join it rather than opening the device again.
pub struct Opened {
    /// Only held, never read: it keeps a strong reference to the stream so it stays open. It is
    /// `None` when the device was not opened ahead, as on Windows when a stream of Sonora's own
    /// plays on it in the other mode, exclusive or shared, which has to close first.
    _device: Option<Arc<Device>>,
}

/// An output device with a stream open on it: which device, and the rate and buffer that stream
/// runs at, as a settings page shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Stable device id.
    pub id: String,

    /// Human-readable device name.
    pub name: String,

    /// What the stream runs at. Every track is resampled to its rate and remixed to its
    /// channels, and integer samples wrap past full scale where floats clip.
    pub format: Format,

    /// The buffer Sonora asks the device for, in frames.
    pub buffer: u32,

    /// The rates `choose_rate` can open the device at, lowest first, the format's among them.
    /// Only that one where the system sets the rate itself.
    pub rates: Vec<u32>,

    /// Whether the device is opened directly: a sound card's own device on Linux, a device Sonora
    /// holds on macOS, or one open exclusively on Windows. Only such a device is switched to the
    /// rate of each track.
    pub direct: bool,

    /// The buffers `choose_buffer` can open the device with, in frames, lowest first, `buffer`
    /// among them.
    pub buffers: Vec<u32>,

    /// What the sound server says of the sink the stream plays on, read again while it is open,
    /// for one of the server's own outputs.
    pub sink: Option<Sink>,
}

/// One open stream on an output device, with the mixer the engines' chains play into.
struct Device {
    /// Which device it is, and the rate and buffer the stream runs at. Its `sink` stays `None`,
    /// since `sink` holds the one kept up to date.
    info: DeviceInfo,

    /// Set by cpal's error callback, on the audio thread, when the stream reports any error but
    /// an underrun, such as the device going away. It is shared with that callback, hence the
    /// `Arc`, and never cleared: a failed stream is replaced, not recovered.
    failed: Arc<AtomicBool>,

    /// Set once the device is no longer the one `resolve_device` names, or runs at another
    /// rate, so no output joins the stream again.
    stale: AtomicBool,

    /// Where each output on the stream hears that it has to reopen.
    listeners: Mutex<Vec<UnboundedSender<()>>>,

    /// What the sound server last said of the sink, which `info` hands out in place of its own.
    sink: Mutex<Option<Sink>>,

    /// The open stream, with the mixer every engine's chain is added to. Dropping it closes the
    /// stream, which happens when the last output lets go of this device.
    stream: Stream,

    /// Whether the stream holds the device exclusively, which only Windows does.
    exclusive: bool,

    /// Whether the stream plays through AVFoundation, so macOS offers Spatialize Stereo for it.
    spatial: bool,

    /// Which outputs play on the stream, and whether it still runs for none of them.
    activity: Mutex<Activity>,
}

/// A stream on an output device: rodio's handle on a cpal stream, or on Windows Sonora's own
/// exclusive one.
enum Stream {
    Shared(MixerDeviceSink),
    #[cfg(windows)]
    Exclusive(output_wasapi::Exclusive),
}

/// How a new stream opens on a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Shared,
    /// Exclusively, or shared when the device cannot be taken, with `Hold::taken` saying why.
    Exclusive,
    /// Exclusively or not at all.
    OnlyExclusive,
}

/// How many outputs play on a stream, and since when it has run for none. A paused stream keeps
/// what it holds and plays that first when it starts again, which after a seek or a reload is the
/// old position, so a stream with nothing playing pauses only once its buffer has played out the
/// silence behind the last sound. Paused, an idle mixer pulls nothing through the chains.
#[derive(Default)]
struct Activity {
    playing: usize,
    /// When the last output stopped, while the stream still runs to play its buffer out.
    resting: Option<Instant>,
}

impl Device {
    /// Returns the stream every engine should play into, opening one if needed.
    ///
    /// The device comes from `resolve_device`: the one chosen in settings, or the system default.
    /// If a healthy stream is already open on that device, it is reused; otherwise a new stream
    /// is opened at the device's own sample rate.
    ///
    /// If the device fails to open, it is recorded as failed, so `resolve_device` skips it from
    /// then on. `resolve_device` is then asked once more, and whatever it names instead, usually
    /// the system default, is tried. If there is nothing else to try, the first error is returned.
    ///
    /// An existing stream on another device is not closed here. The engines still using it keep
    /// it until `spawn_watcher` tells them to reopen, and it closes when the last one lets go.
    fn acquire() -> Result<Arc<Self>> {
        // Opens take turns, so two engines starting together share one stream. Only engines wait
        // on this lock: `active_device_info`, which the settings page calls, reads
        // `ACTIVE_DEVICE`, and that lock is never held across an open, since CoreAudio can take
        // ten seconds to give up on a device.
        let _opening = DEVICE_OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let acquired = resolve_device().and_then(|device| {
            Self::join_or_record(device).or_else(|error| match resolve_device() {
                Ok(device) => Self::join_or_record(device),
                Err(_) => Err(error),
            })
        });
        Self::track_failing(acquired)
    }

    /// Passes `acquired` through, recording whether it failed, so `failing` reports that nothing
    /// plays, and announcing when that changes.
    fn track_failing(acquired: Result<Arc<Self>>) -> Result<Arc<Self>> {
        if DeviceSelection::lock().set_failing(acquired.is_err()) {
            announce_device_changes();
        }
        acquired
    }

    /// The stream on `device`, opened even if it is not the device `resolve_device` would pick,
    /// and exclusively when `exclusive` is set. This is how a device picked in settings is tried
    /// before the engines move onto it, so a device that will not open here, exclusively or at
    /// all, is not recorded as failed, and nothing opens shared in its place. `spatial` says
    /// whether it plays through AVFoundation, which the pick decides before it is chosen.
    fn open_now(device: cpal::Device, exclusive: bool, spatial: bool) -> Result<Arc<Self>> {
        let _opening = DEVICE_OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let id = cpal_ident(&device).context("the output device has no id")?;
        let access = match exclusive {
            true => Access::OnlyExclusive,
            false => Access::Shared,
        };
        Self::join_as(device, id, access, spatial)
    }

    /// `join`, recording a device that would not open so `resolve_device` skips it.
    fn join_or_record(device: cpal::Device) -> Result<Arc<Self>> {
        let id = cpal_ident(&device);
        Self::join(device).inspect_err(|error| {
            if let Some(id) = &id
                && DeviceSelection::lock().record_failure(id, error)
            {
                announce_device_changes();
            }
        })
    }

    /// The open stream on `device`, or a new one, which opens exclusively when the device's
    /// direct copy is chosen, and through AVFoundation on macOS when it is not.
    fn join(device: cpal::Device) -> Result<Arc<Self>> {
        let id = cpal_ident(&device).context("the output device has no id")?;
        let access = match exclusive_chosen(&id) {
            true => Access::Exclusive,
            false => Access::Shared,
        };
        let spatial = wants_spatial(&id);
        Self::join_as(device, id, access, spatial)
    }

    /// The open stream on `device`, the one with id `id`, when it is open as `access` and
    /// `spatial` ask, or a new one opened that way.
    fn join_as(
        device: cpal::Device,
        id: String,
        access: Access,
        spatial: bool,
    ) -> Result<Arc<Self>> {
        let wanted = DeviceSelection::lock().wanted_rate();
        // a stream that fell back to shared stays as long as the hold failure stands
        let exclusive = match access {
            Access::Shared => false,
            Access::Exclusive => wants_exclusive(&id),
            Access::OnlyExclusive => true,
        };
        let current = ACTIVE_DEVICE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade();
        if let Some(open) = current.filter(|open| {
            open.info.id == id
                && open.live()
                && open.exclusive == exclusive
                && open.spatial == spatial
                && (open.exclusive || !output_rate::moved(&device, open.info.format.rate, wanted))
        }) {
            return Ok(open);
        }

        // a stream that opens while a direct device is chosen takes it again if it is not held,
        // which is how a device another app had is retried
        sync_hold();
        wait_until_released(&id);
        let open = Arc::new(Self::open_as(&device, &id, access, spatial)?);
        *ACTIVE_DEVICE.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&open);
        rename_in_background();
        spawn_watcher(Arc::downgrade(&open));
        DeviceSelection::lock().clear_failure(&id);
        announce_device_changes();
        Ok(open)
    }

    /// Opens a new stream on `device` as `access` asks. An exclusive stream that may fall back
    /// opens shared when the device cannot be taken, and `Hold::taken` says why until a stream
    /// takes it again.
    fn open_as(device: &cpal::Device, id: &str, access: Access, spatial: bool) -> Result<Self> {
        if access == Access::Shared {
            return Self::open_when_free(device, id, false, spatial);
        }
        match Self::open_when_free(device, id, true, spatial) {
            Ok(open) => {
                set_hold_failure(None);
                Ok(open)
            }
            Err(error) if access == Access::Exclusive => {
                log::warn!("output: cannot take {id} for direct output: {error:#}");
                set_hold_failure(Some(format!("{error:#}")));
                Self::open_when_free(device, id, false, spatial)
            }
            Err(error) => Err(error),
        }
    }

    /// Opens the device at the rate chosen in settings when it offers it, otherwise at the rate
    /// it runs at, so nothing between here and the hardware converts what Sonora plays. With
    /// `exclusive` set it takes the device from every other app, and with `spatial` set on macOS
    /// it plays through AVFoundation.
    fn open(device: cpal::Device, id: String, exclusive: bool, spatial: bool) -> Result<Self> {
        let (wanted, chosen) = {
            let selection = DeviceSelection::lock();
            (selection.wanted_rate(), selection.buffer)
        };
        let (name, _) = cpal_describe(&device);
        let failed = Arc::new(AtomicBool::new(false));
        if exclusive {
            let (stream, info) = open_exclusive(&id, wanted, chosen, &failed)?;
            return Ok(Self::new(
                DeviceInfo { id, name, ..info },
                failed,
                stream,
                true,
                false,
            ));
        }
        let default = device
            .default_output_config()
            .map_err(|error| anyhow::Error::new(error).context("cannot read the output config"))?;
        let config = output_rate::config(&device, default, wanted);
        let frames = chosen.unwrap_or_else(|| BUFFER_FRAMES * rate_scale(config.sample_rate()));
        let rates = output_rate::rates(&device, &config);
        #[cfg(target_os = "macos")]
        let device = device.with_spatial_audio(spatial);
        let (stream, buffer) = open_stream(device, &id, &config, frames, &failed)?;
        stream.pause();
        let buffers = buffers(&config, buffer);
        let info = DeviceInfo {
            id,
            name,
            format: Format {
                rate: config.sample_rate(),
                channels: config.channels(),
                sample: Sample::of(config.sample_format()),
            },
            buffer,
            rates,
            direct: false,
            buffers,
            sink: None,
        };
        Ok(Self::new(
            info,
            failed,
            Stream::Shared(stream),
            false,
            spatial,
        ))
    }

    /// A device for a stream that has just opened, paused.
    fn new(
        info: DeviceInfo,
        failed: Arc<AtomicBool>,
        stream: Stream,
        exclusive: bool,
        spatial: bool,
    ) -> Self {
        let sink = read_sink(&info.id);
        Self {
            info,
            failed,
            stale: AtomicBool::new(false),
            listeners: Mutex::new(Vec::new()),
            sink: Mutex::new(sink),
            stream,
            exclusive,
            spatial,
            activity: Mutex::default(),
        }
    }

    /// Counts one more output playing and starts the stream if it had paused. A paused stream
    /// whose device is no longer the one to play on is retired instead, so its outputs reopen.
    fn wake(&self) {
        let paused = {
            let activity = self.activity();
            activity.playing == 0 && activity.resting.is_none()
        };
        if paused && self.outdated() {
            log::info!("output: {} changed while paused, reopening", self.info.id);
            self.retire();
        }
        let mut activity = self.activity();
        let rested = activity.playing == 0 && activity.resting.take().is_none();
        if rested && self.live() {
            self.stream.play();
        }
        activity.playing += 1;
        drop(activity);
        if rested {
            NUDGE.wake();
        }
    }

    /// Counts one output fewer playing. Once none is, the stream runs on until `settle` pauses it.
    fn rest(&self) {
        let mut activity = self.activity();
        let Some(left) = activity.playing.checked_sub(1) else {
            return;
        };
        activity.playing = left;
        if left == 0 {
            activity.resting = Some(Instant::now());
        }
    }

    /// `open`, tried again while the device is busy, for as long as `RELEASE_WAIT`, or
    /// `EXCLUSIVE_WAIT` for an exclusive stream, which other apps keep busy too. The stream this
    /// one replaces can still be closing, which the system reports as the device being busy, and
    /// it is not a failure of the device.
    fn open_when_free(
        device: &cpal::Device,
        id: &str,
        exclusive: bool,
        spatial: bool,
    ) -> Result<Self> {
        #[cfg(windows)]
        let wait = match exclusive {
            true => EXCLUSIVE_WAIT,
            false => RELEASE_WAIT,
        };
        #[cfg(not(windows))]
        let wait = RELEASE_WAIT;
        let deadline = Instant::now() + wait;
        loop {
            match Self::open(device.clone(), id.to_owned(), exclusive, spatial) {
                Err(error) if is_busy(&error) && Instant::now() < deadline => {
                    thread::sleep(RELEASE_POLL);
                }
                opened => return opened,
            }
        }
    }

    /// How long the watch waits for its next look: `DEVICE_POLL` while the stream runs, and far
    /// longer once it has paused.
    fn poll(&self) -> Duration {
        let activity = self.activity();
        if activity.playing > 0 || activity.resting.is_some() {
            return DEVICE_POLL;
        }
        #[cfg(target_os = "linux")]
        if output_host::served_id(&self.info.id) && output_host::hearing() {
            return HEARD_POLL;
        }
        IDLE_POLL
    }

    /// Pauses a stream nothing plays on once it has played its buffer out.
    fn settle(&self) {
        let mut activity = self.activity();
        let drained = activity
            .resting
            .is_some_and(|since| since.elapsed() >= self.drain());
        if activity.playing == 0 && drained {
            self.stream.pause();
            activity.resting = None;
        }
    }

    /// How long the stream takes to play out everything it may hold.
    fn drain(&self) -> Duration {
        let frames = f64::from(self.info.buffer * DRAIN_BUFFERS);
        let buffers = Duration::from_secs_f64(frames / f64::from(self.info.format.rate.max(1)));
        match self.spatial {
            true => buffers.max(SPATIAL_DRAIN),
            false => buffers,
        }
    }

    fn activity(&self) -> MutexGuard<'_, Activity> {
        self.activity.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether outputs can still join this stream: it has reported no error, and the watcher has
    /// not found it outdated.
    fn live(&self) -> bool {
        !self.failed.load(Ordering::Acquire) && !self.stale.load(Ordering::Acquire)
    }

    /// Whether the stream has to reopen. That is when it reported an error, when `resolve_device`
    /// now picks another device or none at all, when it should now hold the device exclusively
    /// or let it go, when it should now play through AVFoundation or stop doing so, or when a
    /// shared device has switched to another sample rate.
    fn outdated(&self) -> bool {
        if self.failed.load(Ordering::Acquire) {
            return true;
        }
        let Ok(device) = resolve_device() else {
            return true;
        };
        let wanted = DeviceSelection::lock().wanted_rate();
        let id = self.info.id.as_str();
        cpal_ident(&device).as_deref() != Some(id)
            || self.exclusive != wants_exclusive(id)
            || self.spatial != wants_spatial(id)
            || (!self.exclusive && output_rate::moved(&device, self.info.format.rate, wanted))
    }

    /// Has `changed` hear when the stream has to reopen.
    fn listen(&self, changed: UnboundedSender<()>) {
        let mut listeners = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        listeners.retain(|listener| !listener.is_closed());
        listeners.push(changed);
    }

    /// Marks the stream stale and tells every output on it to reopen.
    fn retire(&self) {
        if self.stale.swap(true, Ordering::AcqRel) {
            return;
        }
        let listeners = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for listener in listeners.iter() {
            listener.send(()).ok();
        }
        drop(listeners);
        announce_device_changes();
    }

    /// Puts one engine's chain into the mixer.
    fn add(&self, source: impl Source + Send + 'static) {
        self.stream.mixer().add(source);
    }

    /// Which device it is and what its stream runs at, with what the sound server last said of
    /// the sink.
    fn info(&self) -> DeviceInfo {
        let direct = self.exclusive || played_directly(&self.info.id);
        // a device is played on directly once it is chosen, which can be after its stream opened
        let rates = direct
            .then(|| held_rates(self.info.format.rate))
            .flatten()
            .unwrap_or_else(|| self.info.rates.clone());
        DeviceInfo {
            sink: self
                .sink
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            direct,
            rates,
            ..self.info.clone()
        }
    }

    /// Asks the sound server about the sink again, returning whether it says something new, such
    /// as another port playing or another rate.
    fn follow_sink(&self) -> bool {
        let now = read_sink(&self.info.id);
        let mut sink = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
        if *sink == now {
            return false;
        }
        *sink = now;
        true
    }
}

/// Raises the calling thread to time-critical priority on Windows, for a thread that decodes into
/// the output queue. WASAPI's own thread already runs in real time, so on a busy CPU it is the
/// decoder that starves and playback breaks up. The decoder sleeps whenever the queue is full, so
/// the raise costs other programs little. Repeated calls on one thread do nothing, and so does
/// every call on other systems.
pub fn raise_decoder_priority() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
        };
        thread_local! {
            static RAISED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        if RAISED.replace(true) {
            return;
        }
        let raised =
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
        if let Err(error) = raised {
            log::warn!("output: cannot raise the decoder thread's priority: {error}");
        }
    }
}

impl Sample {
    fn of(format: cpal::SampleFormat) -> Self {
        use cpal::SampleFormat::*;
        match format {
            I8 | U8 => Self::Integer(8),
            I16 | U16 => Self::Integer(16),
            I24 | U24 => Self::Integer(24),
            I32 | U32 => Self::Integer(32),
            I64 | U64 => Self::Integer(64),
            F32 => Self::Float(32),
            F64 => Self::Float(64),
            _ => Self::Other,
        }
    }
}

impl Sink {
    /// The port that plays, or `None` when the sink has no ports.
    pub fn port(&self) -> Option<&Port> {
        self.ports.get(self.active?)
    }

    /// The port that plays, only when the sink has more than one, so it is worth naming.
    pub fn shown_port(&self) -> Option<&Port> {
        self.port().filter(|_| self.ports.len() > 1)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        announce_device_changes();
    }
}

impl Stream {
    fn mixer(&self) -> &rodio::mixer::Mixer {
        match self {
            Self::Shared(stream) => stream.mixer(),
            #[cfg(windows)]
            Self::Exclusive(stream) => stream.mixer(),
        }
    }

    fn play(&self) {
        match self {
            Self::Shared(stream) => stream.play(),
            #[cfg(windows)]
            Self::Exclusive(stream) => stream.play(),
        }
    }

    fn pause(&self) {
        match self {
            Self::Shared(stream) => stream.pause(),
            #[cfg(windows)]
            Self::Exclusive(stream) => stream.pause(),
        }
    }

    /// Renames the stream on a sound server, which waits on the server's answer. Only
    /// PulseAudio streams have a name to change.
    fn rename(&self, name: &str) {
        #[cfg(target_os = "linux")]
        if let Self::Shared(stream) = self
            && let cpal::platform::StreamInner::PulseAudio(stream) = stream.cpal_stream().as_inner()
            && let Err(error) = stream.set_name(name)
        {
            log::debug!("output: cannot rename the stream: {error}");
        }
        #[cfg(not(target_os = "linux"))]
        let _ = name;
    }

    /// The rate an exclusive stream opens at when no other is wanted, or `None` for a shared one,
    /// which runs at whatever the system runs the device at.
    fn own_rate(&self) -> Option<u32> {
        match self {
            Self::Shared(_) => None,
            #[cfg(windows)]
            Self::Exclusive(stream) => Some(stream.own_rate()),
        }
    }
}

/// One engine's player on the shared device stream. Dropping it ends the player's source in the
/// mixer, and the stream closes once no output is left on it.
pub(crate) struct Output {
    chain: Chain,
    sink: Arc<rodio::Player>,
    /// What every chunk appended to `sink` publishes its format into.
    format: audio::PublishedFormat,
    device: Arc<Device>,
    /// Whether this output counts as playing on the device.
    playing: AtomicBool,
}

impl Output {
    /// Joins the shared stream for packets resampled to its rate already, and runs every sample
    /// through the equalizer and then the volume ramp before it reaches the mixer. `changed`
    /// hears when the stream has to reopen, playing or not.
    pub fn open(chain: Chain, changed: UnboundedSender<()>) -> Result<Self> {
        let device = Device::acquire()?;
        device.listen(changed);
        let (sink, source) = rodio::Player::new();
        let format = audio::PublishedFormat::default();
        let integer = matches!(device.info.format.sample, Sample::Integer(_));
        device.add(chain.apply(source, format.clone(), device.info.format.rate, integer));
        Ok(Self {
            chain,
            sink: Arc::new(sink),
            format,
            device,
            playing: AtomicBool::new(false),
        })
    }

    pub fn sink(&self) -> &Arc<rodio::Player> {
        &self.sink
    }

    /// Plays the sink, starting the shared stream if it was resting.
    pub fn play(&self) {
        if !self.playing.swap(true, Ordering::Relaxed) {
            self.device.wake();
        }
        self.sink.play();
    }

    /// Pauses the sink, and the shared stream once no other output plays and it has played out.
    pub fn pause(&self) {
        self.sink.pause();
        self.rest();
    }

    /// Stops counting this output as playing, leaving the sink as it is, so the shared stream
    /// pauses once no other output plays and it has played out.
    pub fn rest(&self) {
        if self.playing.swap(false, Ordering::Relaxed) {
            self.device.rest();
        }
    }

    /// Where a chunk appended to `sink` publishes its format, so the chain knows what it plays.
    pub fn format(&self) -> &audio::PublishedFormat {
        &self.format
    }

    /// The rate the device runs at, which every packet is resampled to before it is heard.
    pub fn rate(&self) -> u32 {
        self.device.info.format.rate
    }

    pub fn set_volume(&self, gain: f32) {
        self.chain.volume.set(gain);
    }

    /// Whether the stream reported an error or has to reopen, so what this output holds can no
    /// longer be heard as it should. Every output on the stream sees it.
    pub fn failed(&self) -> bool {
        !self.device.live()
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if *self.playing.get_mut() {
            self.device.rest();
        }
    }
}

/// Every output device the system offers. On Linux with a sound server that is the server's own
/// outputs, followed by each sound card's direct device. This opens devices on some platforms, so
/// call it off the UI thread.
pub fn devices() -> Vec<DeviceOption> {
    let host = host();
    let system = system_default(&host);
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut options: Vec<DeviceOption> = devices
        .filter_map(|device| {
            let id = cpal_ident(&device)?;
            let (name, detail) = cpal_describe(&device);
            let option = DeviceOption {
                system: system.as_ref() == Some(&id),
                id,
                card: None,
                label: name.clone(),
                name,
                detail,
                direct: false,
                sink: None,
            };
            #[cfg(target_os = "linux")]
            let option = output_host::listed(&device, option)?;
            Some(option)
        })
        .collect();
    #[cfg(target_os = "linux")]
    if output_host::is_server(&host) {
        let mut sinks = output_host::sinks();
        for option in &mut options {
            option.sink = sinks.remove(&option.id);
        }
        options.extend(output_alsa::direct_devices());
    }
    // macOS and Windows list every device a second time, to be played on directly, which takes
    // it from every other app
    if DIRECT_COPIES {
        let direct: Vec<DeviceOption> = options
            .iter()
            .map(|option| DeviceOption {
                id: format!("{DIRECT}{}", option.id),
                direct: true,
                system: false,
                sink: None,
                ..option.clone()
            })
            .collect();
        options.extend(direct);
    }
    // ALSA can list one card both by name and by number, which come out as one id
    let mut seen = HashSet::new();
    options.retain(|option| seen.insert(option.id.clone()));
    options
}

/// Whether a device id saved in settings can never name a device here again, so it should be
/// forgotten rather than waited for. That is an id that does not parse, or an ALSA device other
/// than a sound card's own once a sound server plays. Asks the system, so call it off the UI
/// thread.
pub fn retired(id: &str) -> bool {
    match plain(id).parse::<cpal::DeviceId>() {
        Err(_) => true,
        #[cfg(target_os = "linux")]
        Ok(id) => {
            id.host() == cpal::HostId::Alsa
                && !output_alsa::is_direct(id.id())
                && output_host::is_server(&host())
        }
        #[cfg(not(target_os = "linux"))]
        Ok(_) => false,
    }
}

/// Opens the device with `id`, or the system's default when `id` is `None`, as a device picked in
/// settings is tried before anything moves onto it. A device that will not open is not
/// remembered: the pick is simply not taken. This blocks for as long as the system takes, which
/// CoreAudio can stretch to ten seconds, so call it off the UI thread.
pub fn open(id: Option<&str>) -> Result<Opened> {
    let host = host();
    let device = match id {
        Some(id) => find_device(&host, id).context("the device is not connected")?,
        None => host
            .default_output_device()
            .context("no audio output device")?,
    };
    let direct = id.filter(|id| is_direct(id));
    if let Some(id) = direct.filter(|_| cfg!(target_os = "macos")) {
        // the hold is only tried here and let go again, since the engines have not moved yet
        // and the device it would take is not the one playing
        Hog::acquire(plain(id))
            .context("cannot take the device for direct output")?
            .context("the device is not connected")?;
    }
    // on Windows a device's exclusive and shared streams shut each other out, and on macOS a
    // direct pick plays without AVFoundation, so a stream of Sonora's own on it in the other
    // mode has to close first, which it does once it is chosen
    let exclusive = cfg!(windows) && direct.is_some();
    let spatial = cfg!(target_os = "macos") && direct.is_none();
    if cpal_ident(&device).is_some_and(|id| open_in_other_mode(&id, exclusive, spatial)) {
        return Ok(Opened { _device: None });
    }
    Ok(Opened {
        _device: Some(Device::open_now(device, exclusive, spatial)?),
    })
}

/// Calls the stream `name` on a sound server, now and whenever it reopens, so volume mixers can
/// show what plays.
pub fn name_stream(name: String) {
    if !cfg!(target_os = "linux") {
        return;
    }
    *STREAM_NAME.lock().unwrap_or_else(PoisonError::into_inner) = Some(name);
    rename_in_background();
}

/// Gives the open stream the newest name on a thread of its own, since a rename waits on the
/// server. Does nothing until a name is set.
fn rename_in_background() {
    if !cfg!(target_os = "linux") {
        return;
    }
    thread::spawn(|| {
        let _turn = RENAMING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(name) = STREAM_NAME
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        let Some(device) = ACTIVE_DEVICE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade()
        else {
            return;
        };
        device.stream.rename(&name);
    });
}

/// Plays on the device with `id` from now on, or on the system's default when `id` is `None`.
/// The chosen device gives way to the default while it is not connected or would not open.
/// Every device is tried afresh.
pub fn choose_device(id: Option<String>) {
    DeviceSelection::lock().choose(id);
    if cfg!(windows) {
        set_hold_failure(None);
    }
    sync_hold_in_background();
    announce_device_changes();
}

/// How another program reaches the device chosen in settings, or `None` while Sonora follows the
/// system's default, the device is not connected or nothing outside can share it. Asks the
/// system, so call it off the UI thread.
pub fn chosen_route() -> Option<Route> {
    let id = DeviceSelection::lock().chosen.clone()?;
    let route = route(&id)?;
    find_device(&host(), &id)?;
    Some(route)
}

/// How another program reaches the device with `id`, or `None` when it cannot share it: a device
/// played on directly, or a sound card's own ALSA device.
pub fn route(id: &str) -> Option<Route> {
    if is_direct(id) {
        return None;
    }
    route_of(id.parse().ok()?)
}

/// Whether this system can switch a device to the rate of each track, which is where the rate a
/// stream opens at reaches the hardware: Linux, macOS, and Windows in exclusive mode. A sound
/// server and Windows in shared mode set the rate themselves.
pub const fn match_rate_supported() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos", windows))
}

/// Turns following each track's sample rate on or off. While it is on and a direct output plays,
/// the device runs at the rate each track was made at, or the nearest it offers. A shared output
/// is never switched, since the rate is every other app's too.
pub fn choose_match_rate(on: bool) {
    {
        let mut selection = DeviceSelection::lock();
        selection.match_rate = on;
        selection.track_rate = None;
    }
    reopen_at_wanted();
}

/// Whether `id` names a device opened directly, past whatever else would share it. On Linux that
/// is a sound card's own ALSA device. On macOS and Windows it is any device with the direct marker,
/// which takes the device from other apps with CoreAudio's hog mode or WASAPI's exclusive mode.
pub fn is_direct(id: &str) -> bool {
    if DIRECT_COPIES {
        return id.starts_with(DIRECT);
    }
    #[cfg(target_os = "linux")]
    if let Ok(id) = id.parse::<cpal::DeviceId>() {
        return id.host() == cpal::HostId::Alsa && output_alsa::is_direct(id.id());
    }
    false
}

/// Whether `id` is the direct form of a device that is also listed shared, which devices rules
/// have no use for, since both play on the same output.
pub fn is_direct_copy(id: &str) -> bool {
    DIRECT_COPIES && id.starts_with(DIRECT)
}

/// `id` without the marker a macOS or Windows device carries when it is opened directly, which is
/// the id cpal knows it by, and the id a failure of the device is recorded under.
pub fn plain(id: &str) -> &str {
    match DIRECT_COPIES {
        true => id.strip_prefix(DIRECT).unwrap_or(id),
        false => id,
    }
}

/// Why the chosen direct device could not be taken, if it could not the last time it tried. The
/// device plays on shared. `watch_device_changes` fires when it changes.
pub fn hold_failure() -> Option<String> {
    Hold::lock().taken.clone()
}

/// Why the device could not be switched to a rate, if it could not the last time it tried. The
/// track is resampled to the rate the device runs at. `watch_device_changes` fires when it changes.
pub fn rate_failure() -> Option<String> {
    Hold::lock().rate.clone()
}

/// Lets the device go, as when the app quits, at the rate chosen in settings if there is one, so it
/// is not left at a track's rate.
pub fn release_hold() {
    let rate = DeviceSelection::lock().rate;
    let mut hold = Hold::lock();
    if let Some(hog) = hold.hog.as_mut() {
        hog.leave_at(rate);
    }
    hold.hog = None;
}

/// Runs `sync_hold` on its own thread, since taking a device can wait on the system.
fn sync_hold_in_background() {
    if !cfg!(target_os = "macos") {
        return;
    }
    thread::spawn(sync_hold);
}

/// Makes what Sonora holds the chosen device when that is a direct one, and nothing otherwise. A
/// device already held is kept, so this costs nothing when nothing changed. A device that is not
/// connected is not an error: it is taken once it is. Only macOS holds a device, since on Linux
/// opening a direct device is what keeps the sound server off it.
fn sync_hold() {
    if !cfg!(target_os = "macos") {
        return;
    }
    // taking a device waits on the system, so the hold itself is only locked to swap it, which
    // keeps what reads it from waiting along
    let _syncing = SYNCING.lock().unwrap_or_else(PoisonError::into_inner);
    let (target, rate) = {
        let selection = DeviceSelection::lock();
        let target = selection
            .chosen
            .as_deref()
            .filter(|id| is_direct(id))
            .map(|id| plain(id).to_owned());
        (target, selection.rate)
    };
    let (old, before) = {
        let mut hold = Hold::lock();
        if hold.hog.as_ref().map(Hog::id) == target.as_deref() {
            return;
        }
        let before = (hold.hog.is_some(), hold.taken.clone(), hold.rate.clone());
        hold.taken = None;
        hold.rate = None;
        (hold.hog.take(), before)
    };
    if let Some(mut old) = old {
        // dropping it puts the device back at the rate it is left at
        old.leave_at(rate);
    }

    let (mut hog, mut taken, mut rate_failure) = (None, None, None);
    if let Some(id) = target {
        match Hog::acquire(&id) {
            Ok(Some(mut held)) => {
                let wanted = DeviceSelection::lock().wanted_rate();
                if let Some(wanted) = wanted.filter(|wanted| held.rates().contains(wanted)) {
                    rate_failure = held
                        .set_rate(wanted)
                        .err()
                        .map(|error| format!("{error:#}"));
                }
                hog = Some(held);
            }
            Ok(None) => {}
            Err(error) => {
                log::warn!("output: cannot take {id} for direct output: {error:#}");
                taken = Some(format!("{error:#}"));
            }
        }
    }
    let changed = {
        let mut hold = Hold::lock();
        hold.hog = hog;
        hold.taken = taken;
        hold.rate = rate_failure;
        before != (hold.hog.is_some(), hold.taken.clone(), hold.rate.clone())
    };
    if changed {
        announce_device_changes();
    }
}

/// The rates the device held offers, with `current` among them, or `None` when no device is held.
fn held_rates(current: u32) -> Option<Vec<u32>> {
    let mut rates = Hold::lock()
        .hog
        .as_ref()
        .map(|hog| hog.rates().to_vec())
        .filter(|rates| !rates.is_empty())?;
    if !rates.contains(&current) {
        rates.push(current);
        rates.sort_unstable();
    }
    Some(rates)
}

/// Whether the device with cpal id `id` is played on directly: it is the chosen one, it is a
/// direct device, and where that takes a hold, Sonora has it. On Windows only an exclusive stream
/// plays directly, and it says so itself.
fn played_directly(id: &str) -> bool {
    if cfg!(windows) {
        return false;
    }
    direct_chosen(id)
        && (!cfg!(target_os = "macos") || Hold::lock().hog.as_ref().map(Hog::id) == Some(id))
}

/// Whether the device chosen in settings is the direct copy of the device with cpal id `id`.
fn direct_chosen(id: &str) -> bool {
    DeviceSelection::lock()
        .chosen
        .as_deref()
        .is_some_and(|chosen| is_direct(chosen) && plain(chosen) == id)
}

/// Whether a stream on the device with cpal id `id` opens exclusively: on Windows, when the
/// device chosen is its direct copy.
fn exclusive_chosen(id: &str) -> bool {
    cfg!(windows) && direct_chosen(id)
}

/// Whether a stream on the device with cpal id `id` plays through AVFoundation, so macOS offers
/// Spatialize Stereo for it: on macOS, unless the device is chosen for direct output, which
/// Sonora plays on untouched.
fn wants_spatial(id: &str) -> bool {
    cfg!(target_os = "macos") && !direct_chosen(id)
}

/// Whether a stream on the device with cpal id `id` should hold it exclusively now: its direct
/// copy is chosen, and the last stream that tried has not found the device taken.
fn wants_exclusive(id: &str) -> bool {
    exclusive_chosen(id) && Hold::lock().taken.is_none()
}

/// Records why the chosen direct device could not be taken, or that nothing stands in the way,
/// announcing when that changes.
fn set_hold_failure(failure: Option<String>) {
    let changed = std::mem::replace(&mut Hold::lock().taken, failure.clone()) != failure;
    if changed {
        announce_device_changes();
    }
}

/// Whether a stream of Sonora's own is open on the device with cpal id `id` in another mode than
/// `exclusive` and `spatial` ask for.
fn open_in_other_mode(id: &str, exclusive: bool, spatial: bool) -> bool {
    // the lock is let go before the stream, whose drop can wait on the device
    let open = ACTIVE_DEVICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade();
    open.is_some_and(|open| {
        open.info.id == id && (open.exclusive != exclusive || open.spatial != spatial)
    })
}

/// Opens the WASAPI device with cpal id `id` exclusively, at `wanted` when it takes it, with a
/// buffer of `buffer` frames or the default. Returns the stream and what it runs at, under the
/// device's id but without its name, which the caller fills in.
#[cfg(windows)]
fn open_exclusive(
    id: &str,
    wanted: Option<u32>,
    buffer: Option<u32>,
    failed: &Arc<AtomicBool>,
) -> Result<(Stream, DeviceInfo)> {
    let parsed: cpal::DeviceId = id.parse().context("the device has no WASAPI id")?;
    let stream = output_wasapi::Exclusive::open(parsed.id(), wanted, buffer, failed.clone())?;
    let info = DeviceInfo {
        id: id.to_owned(),
        name: String::new(),
        format: stream.format(),
        buffer: stream.buffer(),
        rates: stream.rates().to_vec(),
        direct: true,
        buffers: stream.buffers().to_vec(),
        sink: None,
    };
    Ok((Stream::Exclusive(stream), info))
}

/// Always an error: only Windows opens a device exclusively through its own stream.
#[cfg(not(windows))]
fn open_exclusive(
    _id: &str,
    _wanted: Option<u32>,
    _buffer: Option<u32>,
    _failed: &Arc<AtomicBool>,
) -> Result<(Stream, DeviceInfo)> {
    bail!("exclusive output is only available on Windows")
}

/// Waits until the stream open on the device with cpal id `id`, which is about to be replaced, has
/// closed, for as long as `RELEASE_WAIT`. The engines drop their outputs on it on another thread,
/// and a device a stream holds exclusively cannot be opened again before they have.
fn wait_until_released(id: &str) {
    let deadline = Instant::now() + RELEASE_WAIT;
    loop {
        let old = ACTIVE_DEVICE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade();
        match old {
            Some(old) if old.info.id == id && Instant::now() < deadline => {
                drop(old);
                thread::sleep(RELEASE_POLL);
            }
            _ => return,
        }
    }
}

/// The stream on a direct device, if one is open, as `Device::info` reads it now.
fn active_direct() -> Option<DeviceInfo> {
    let open = ACTIVE_DEVICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade()?;
    Some(open.info()).filter(|info| info.direct)
}

/// Runs the direct device at the rate a track made at `track` Hz plays best at, when following
/// the track's rate is on. The stream on it reopens at the new rate. A device that refuses leaves
/// everything as it was, so the track is resampled to the rate it runs at.
pub(crate) fn follow_track_rate(track: u32) {
    let Some(open) = active_direct() else {
        return;
    };
    {
        let mut selection = DeviceSelection::lock();
        if !selection.match_rate {
            return;
        }
        let Some(wanted) = output_hog::pick_rate(track, &open.rates) else {
            return;
        };
        selection.track_rate = Some(wanted);
    }
    reopen_at_wanted();
}

/// Opens devices at `rate` from now on where they offer it, or at the rate they run at when
/// `None`. A stream open at another rate is retired, so every output on it reopens at the new one.
pub fn choose_rate(rate: Option<u32>) {
    DeviceSelection::lock().rate = rate;
    reopen_at_wanted();
}

/// Has the stream on the device run at the rate now wanted: the track's while following tracks,
/// otherwise the one chosen in settings. A device Sonora holds is set to it, and its stream
/// follows once the device has. Any other is reopened at it, where it offers it. With no rate
/// wanted a held device goes back to the rate it had before it was taken.
fn reopen_at_wanted() {
    let open = ACTIVE_DEVICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade();
    let wanted = DeviceSelection::lock().wanted_rate();
    let mut hold = Hold::lock();
    if let Some(hog) = hold.hog.as_mut() {
        let failure = match wanted {
            Some(wanted) if hog.rate() != Some(wanted) && hog.rates().contains(&wanted) => {
                log::info!("output: running {} at {wanted} Hz", hog.id());
                hog.set_rate(wanted).err()
            }
            Some(_) => None,
            None => hog.restore().err(),
        }
        .map(|error| {
            log::warn!("output: {error:#}");
            format!("{error:#}")
        });
        let changed = failure != hold.rate;
        hold.rate = failure;
        drop(hold);
        if changed {
            announce_device_changes();
        }
        return;
    }
    drop(hold);
    // an exclusive stream goes back to the device's own rate once no other is wanted
    let target = wanted.or_else(|| open.as_ref()?.stream.own_rate());
    if let Some(rate) = target
        && let Some(open) = open
        && rate != open.info.format.rate
        && open.info.rates.contains(&rate)
    {
        log::info!("output: reopening {} at {rate} Hz", open.info.id);
        open.retire();
    }
}

/// Asks devices for a buffer of `frames` from now on, as far as they allow it, or for
/// `BUFFER_FRAMES` scaled to their rate when `None`. A stream open with another buffer is
/// retired, so every output on it reopens with the new one.
pub fn choose_buffer(frames: Option<u32>) {
    DeviceSelection::lock().buffer = frames;
    let open = ACTIVE_DEVICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade();
    if let Some(frames) = frames
        && let Some(open) = open
        && frames != open.info.buffer
        && open.info.buffers.contains(&frames)
    {
        log::info!("output: reopening {} with {frames} frames", open.info.id);
        open.retire();
    }
}

/// The device every engine plays on, if a stream is open on one.
pub fn active_device_info() -> Option<DeviceInfo> {
    let device = ACTIVE_DEVICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .upgrade()?;
    Some(device.info())
}

/// The device that last would not open, and why, if one has not opened since.
pub fn latest_device_failure() -> Option<Failure> {
    DeviceSelection::lock().latest_failure().cloned()
}

/// A watch that moves on whenever a stream opens or closes, a device would not open, or the sound
/// server says something new of the sink the stream plays on.
pub fn watch_device_changes() -> watch::Receiver<()> {
    DEVICE_CHANGES.subscribe()
}

/// Tells every `watch_device_changes` watcher that the stream or its sink changed, and wakes the
/// streams' own watches, since whatever changed may have outdated a stream.
fn announce_device_changes() {
    DEVICE_CHANGES.send_modify(|_| {});
    NUDGE.wake();
}

/// Where the system lets someone change the device's sample rate, as a URI to open, or `None` on
/// a system that has no such place. `device` is the `DeviceInfo::id` of the device playing, if
/// any; Windows opens that device's own page, and its general sound page without one.
pub fn system_audio_settings_uri(device: Option<&str>) -> Option<String> {
    if cfg!(target_os = "macos") {
        Some("file:///System/Applications/Utilities/Audio%20MIDI%20Setup.app".to_owned())
    } else if cfg!(target_os = "windows") {
        // a WASAPI id is the endpoint id the device properties page takes
        let endpoint = device
            .and_then(|id| id.parse::<cpal::DeviceId>().ok())
            .map(|id| id.id().to_owned());
        Some(match endpoint {
            Some(endpoint) => format!("ms-settings:sound-properties?endpointId={endpoint}"),
            None => "ms-settings:sound".to_owned(),
        })
    } else {
        None
    }
}

/// Picks the device Sonora should play on right now.
///
/// 1. The device chosen in settings, if one is chosen, it is connected, and it has not failed to
///    open.
/// 2. Otherwise the system's default output, if it has not failed to open.
/// 3. Otherwise an error: there is no device, the default has failed too, or it has no id to
///    tell it apart by.
///
/// A device that failed to open is skipped until it is chosen again (`choose_device` clears the
/// failures) or it is unplugged and plugged back in, which `forget_gone` notices at the start of
/// each call.
fn resolve_device() -> Result<cpal::Device> {
    let host = host();
    forget_gone(&host);

    // First try the device chosen in settings, if it has not failed to open and is connected.
    // read in its own block, so the lock is let go before the system is asked for the device
    let chosen = {
        let selection = DeviceSelection::lock();
        selection
            .chosen
            .clone()
            .filter(|id| !selection.has_failed(plain(id)))
    };
    if let Some(id) = chosen
        && let Some(device) = find_device(&host, &id)
    {
        return Ok(device);
    }

    // Otherwise try the system's default output, if it has not failed to open.
    let device = host
        .default_output_device()
        .context("no audio output device")?;
    let Some(id) = cpal_ident(&device) else {
        bail!("the default output device has no id");
    };
    if DeviceSelection::lock().has_failed(&id) {
        bail!("the default output device would not open");
    }

    Ok(device)
}

/// Whether there is an output device to play on. A device can be missing for as long as it
/// takes a headset to reconnect, so the engines ask again rather than give up.
pub fn output_available() -> bool {
    resolve_device().is_ok()
}

/// Whether a stream on the device to play on opens right now. The stream is the shared one, so
/// it closes again at once unless an output already plays on it.
///
/// A system default that would not open is tried again, in case whatever held it has let go,
/// which `resolve_device` alone never does. A device chosen in settings that would not open is
/// not tried again.
pub(crate) fn output_openable() -> bool {
    if output_available() {
        return Device::acquire().is_ok();
    }
    let Some(device) = host().default_output_device() else {
        return false;
    };
    let chosen_and_failed = cpal_ident(&device).is_some_and(|id| {
        let selection = DeviceSelection::lock();
        selection.chosen_plain() == Some(id.as_str()) && selection.has_failed(&id)
    });
    if chosen_and_failed {
        return false;
    }
    let _opening = DEVICE_OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    Device::track_failing(Device::join_or_record(device)).is_ok()
}

/// Whether the last attempt to get a stream to play on failed, so whatever plays is not heard:
/// every device to try would not open, or there was none. On Linux ALSA always names a default
/// device, so this rather than `output_available` is what tells that the sound cannot get out.
/// `watch_device_changes` fires when it changes.
pub fn failing() -> bool {
    DeviceSelection::lock().failing
}

#[cfg(target_os = "linux")]
pub use output_alsa::missing_bridge;

#[cfg(not(target_os = "linux"))]
pub fn missing_bridge() -> Option<Server> {
    None
}

/// The key device rules know an output by: the device's id, and for a sound server's sink the
/// port that plays after a `#`, so headphones and speakers on one card are two outputs.
pub fn output_key(device: &str, port: Option<&Port>) -> String {
    match port {
        Some(port) => format!("{device}#{}", port.id),
        None => device.to_owned(),
    }
}

/// The key an output saved by an older Sonora goes by now, or `None` when `key` is current.
/// Device rules once keyed a sound server's sink by its bare name, which cpal now puts behind its
/// `pulseaudio` host.
#[cfg(target_os = "linux")]
pub fn upgrade_output_key(key: &str) -> Option<String> {
    let device = key.split_once('#').map_or(key, |(device, _)| device);
    if device.parse::<cpal::DeviceId>().is_ok() {
        return None;
    }
    Some(format!("{}:{key}", cpal::HostId::PulseAudio))
}

/// The key an output saved by an older Sonora goes by now. Every key is current here, since only
/// Linux ever keyed a sound server's sink.
#[cfg(not(target_os = "linux"))]
pub fn upgrade_output_key(_key: &str) -> Option<String> {
    None
}

/// What the sound server says of the sink behind the device `id`, or `None` for any other device.
/// It asks the server, so call it off the UI thread.
#[cfg(target_os = "linux")]
fn read_sink(id: &str) -> Option<Sink> {
    output_host::sink(id)
}

/// What the sound server says of the sink behind the device `id`. There is no sound server here.
#[cfg(not(target_os = "linux"))]
fn read_sink(_id: &str) -> Option<Sink> {
    None
}

/// Forgets the failures of devices that have left the system, so one that comes back is tried
/// again.
fn forget_gone(host: &cpal::Host) {
    // the system is asked without the lock held, since `latest_device_failure` reads it on the
    // UI thread
    let ids = DeviceSelection::lock().failed_ids();
    let gone: Vec<String> = ids
        .into_iter()
        .filter(|id| find_device(host, id).is_none())
        .collect();
    if !gone.is_empty() {
        DeviceSelection::lock().forget(&gone);
    }
}

/// The host Sonora plays through. On Windows the calling thread joins COM's multithreaded
/// apartment first and stays in it until it exits.
#[cfg(not(target_os = "linux"))]
fn host() -> cpal::Host {
    // Every cpal call goes through here first, so a thread joins the multithreaded apartment
    // before cpal would put it in a single-threaded one. From a single-threaded apartment WASAPI
    // now and then fails to open the default device just after the system switches it, with
    // `RPC_E_CHANGED_MODE`. A bare cpal program does not hit that, so something else in Sonora
    // that uses COM plays a part, but from the multithreaded apartment the new default opens
    // every time. A thread already in an apartment, such as the UI thread, stays in it.
    #[cfg(windows)]
    {
        use std::mem::DropGuard;
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

        thread_local! {
            static APARTMENT: DropGuard<bool, fn(bool)> = DropGuard::new(
                unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok(),
                |entered| {
                    if entered {
                        unsafe { CoUninitialize() };
                    }
                },
            );
        }
        APARTMENT.with(|_| {});
    }
    cpal::default_host()
}

/// The id of the device the system plays its default output on, as `devices` lists it, or `None`
/// when the default is not one of the listed devices.
#[cfg(target_os = "linux")]
fn system_default(host: &cpal::Host) -> Option<String> {
    output_host::system_default(host)
}

/// The id of the device the system plays its default output on, as `devices` lists it.
#[cfg(not(target_os = "linux"))]
fn system_default(host: &cpal::Host) -> Option<String> {
    host.default_output_device()
        .and_then(|device| cpal_ident(&device))
}

/// How another program reaches the shared device `id`. Only a sound server's sink is shared on
/// Linux.
#[cfg(target_os = "linux")]
fn route_of(id: cpal::DeviceId) -> Option<Route> {
    (id.host() == cpal::HostId::PulseAudio).then(|| Route::Sink(id.id().to_owned()))
}

/// How another program reaches the shared device `id`, which cpal names by the same Core Audio
/// UID or WASAPI endpoint id as the system does.
#[cfg(not(target_os = "linux"))]
fn route_of(id: cpal::DeviceId) -> Option<Route> {
    Some(Route::Device(id.id().to_owned()))
}

/// The device saved as `id`, looked up on `host`, or on Linux on the ALSA host for a sound card's
/// own device. `None` when it is not connected or `id` names nothing here.
fn find_device(host: &cpal::Host, id: &str) -> Option<cpal::Device> {
    let id: cpal::DeviceId = plain(id).parse().ok()?;
    #[cfg(target_os = "linux")]
    if id.host() == cpal::HostId::Alsa {
        return output_alsa::device(host, id.id());
    }
    if id.host() != host.id() {
        return None;
    }
    host.device_by_id(&id)
}

/// The id Sonora saves for `device`, or `None` when cpal cannot read one. It is cpal's id, with an
/// ALSA sound card named rather than numbered, since the numbers change as cards come and go.
fn cpal_ident(device: &cpal::Device) -> Option<String> {
    let id = device.id().ok()?;
    #[cfg(target_os = "linux")]
    if id.host() == cpal::HostId::Alsa {
        let pcm = output_alsa::named(id.id());
        return Some(cpal::DeviceId::new(cpal::HostId::Alsa, &pcm).to_string());
    }
    Some(id.to_string())
}

/// The name the system shows for `device`, or its id when it has none, and the lines of its
/// description that do not repeat the name, joined.
fn cpal_describe(device: &cpal::Device) -> (String, Option<String>) {
    let Ok(description) = device.description() else {
        let name = device
            .id()
            .map(|id| id.to_string())
            .unwrap_or_else(|_| "unknown".to_owned());
        return (name, None);
    };
    let name = description.name();
    let lines: Vec<&str> = description
        .extended()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != name)
        .collect();
    let detail = match lines.is_empty() {
        true => None,
        false => Some(lines.join(" · ")),
    };
    (name.to_owned(), detail)
}

/// The buffers in `BUFFERS`, scaled to `config`'s rate, that `config` allows, with `buffer`, the
/// one the stream asked for, lowest first.
fn buffers(config: &cpal::SupportedStreamConfig, buffer: u32) -> Vec<u32> {
    let scale = rate_scale(config.sample_rate());
    let mut buffers: Vec<u32> = BUFFERS
        .into_iter()
        .map(|frames| frames * scale)
        .filter(|frames| buffer_range(config).is_none_or(|(min, max)| (min..=max).contains(frames)))
        .collect();
    if !buffers.contains(&buffer) {
        buffers.push(buffer);
        buffers.sort_unstable();
    }
    buffers
}

/// How many times `BUFFER_BASE_RATE` a device at `rate` Hz runs, rounded up to a power of two, so
/// a buffer counted at 48 kHz lasts about as long on it. 44.1 and 48 kHz keep the frames as
/// they are, 384 kHz takes eight times as many.
fn rate_scale(rate: u32) -> u32 {
    rate.div_ceil(BUFFER_BASE_RATE).max(1).next_power_of_two()
}

/// The buffers `config` allows, in frames, as `(min, max)`, or `None` when the device does not
/// say. An empty range says nothing either.
///
/// On Windows cpal reports a shared-mode device's period as both ends of the range, although
/// shared mode takes any buffer and only the period between callbacks is fixed. Held to it, the
/// stream gets a single 10 ms period and crackles whenever the system is busy, so a range that
/// narrow there is read as no limit. A hardware-offloaded device reports a real, wider range.
fn buffer_range(config: &cpal::SupportedStreamConfig) -> Option<(u32, u32)> {
    match *config.buffer_size() {
        cpal::SupportedBufferSize::Range { max: 0, .. } => None,
        #[cfg(windows)]
        cpal::SupportedBufferSize::Range { min, max } if min == max => None,
        cpal::SupportedBufferSize::Range { min, max } => Some((min, max.max(min))),
        cpal::SupportedBufferSize::Unknown => None,
    }
}

/// Opens the stream on `device` in `config` with a buffer of `frames`, as far as the device
/// allows it, flagging `failed` when the device reports an error. Returns the stream and the
/// buffer it asked for, in frames.
fn open_stream(
    device: cpal::Device,
    id: &str,
    config: &cpal::SupportedStreamConfig,
    frames: u32,
    failed: &Arc<AtomicBool>,
) -> Result<(MixerDeviceSink, u32)> {
    let frames = match buffer_range(config) {
        Some((min, max)) => frames.clamp(min, max),
        None => frames,
    };
    let latency = f64::from(frames) * 1_000. / f64::from(config.sample_rate().max(1));
    log::info!(
        "output: using {} at {} Hz, {} channels, {}, {frames} frames ({latency:.1} ms)",
        id,
        config.sample_rate(),
        config.channels(),
        config.sample_format()
    );

    let stream_failed = failed.clone();
    let builder = DeviceSinkBuilder::default()
        .with_device(device)
        .with_config(&config.config())
        .with_buffer_size(cpal::BufferSize::Fixed(frames))
        .with_sample_format(config.sample_format())
        .with_error_callback(move |error| match error.kind() {
            cpal::ErrorKind::Xrun => log::debug!("output: buffer underrun"),
            // the server moves a stream that follows the default on its own
            cpal::ErrorKind::DeviceChanged => log::info!("output: the system default moved"),
            cpal::ErrorKind::RealtimeDenied => log::debug!("output: {error}"),
            _ => {
                log::warn!("output: audio output failed: {error}");
                stream_failed.store(true, Ordering::Release);
                NUDGE.wake();
            }
        });
    let mut stream = builder
        .open_stream()
        .map_err(|error| anyhow::Error::new(error).context("cannot open the audio output"))?;
    stream.log_on_drop(false);
    Ok((stream, frames))
}

/// Checks the device until its stream closes or needs to reopen, reports sink changes, and pauses
/// a drained stream. The wait follows `Device::poll` and ends early when a change nudges it.
fn spawn_watcher(device: Weak<Device>) {
    let spawned = thread::Builder::new()
        .name("output-watch".to_owned())
        .spawn(move || {
            let mut seen = NUDGE.count();
            let mut looked = Instant::now();
            // the first look comes as soon as a running stream's, since a change made while the
            // stream opened was counted before `seen` and wakes nothing
            let mut poll = DEVICE_POLL;
            loop {
                NUDGE.wait(seen, poll.saturating_sub(looked.elapsed()));
                // a burst of events is looked at no more often than a running stream
                thread::sleep(DEVICE_POLL.saturating_sub(looked.elapsed()));
                let Some(device) = device.upgrade() else {
                    return;
                };
                // read before looking, so what is announced meanwhile is looked at again
                seen = NUDGE.count();
                looked = Instant::now();
                #[cfg(target_os = "linux")]
                if output_host::served_id(&device.info.id) {
                    output_host::hear_changes(|| NUDGE.wake());
                }
                if device.stale.load(Ordering::Acquire) {
                    return;
                }
                if device.outdated() {
                    log::info!("output: {} changed, reopening", device.info.id);
                    device.retire();
                    return;
                }
                if device.follow_sink() {
                    announce_device_changes();
                }
                device.settle();
                poll = device.poll();
            }
        });
    if let Err(error) = spawned {
        log::warn!("output: cannot watch the output device: {error}");
    }
}

/// A count that moves on every time a watch should look before its poll is up, and the wait for
/// it to move.
struct Nudge {
    count: Mutex<u64>,
    moved: Condvar,
}

impl Nudge {
    const fn new() -> Self {
        Self {
            count: Mutex::new(0),
            moved: Condvar::new(),
        }
    }

    /// Moves the count on and wakes every watch waiting for that.
    fn wake(&self) {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.moved.notify_all();
    }

    fn count(&self) -> u64 {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the count is no longer `seen`, or for `timeout`, whichever comes first.
    fn wait(&self, seen: u64, timeout: Duration) {
        let count = self.count.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.moved
                .wait_timeout_while(count, timeout, |count| *count == seen)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// Whether opening a device failed because something else, perhaps a stream of Sonora's own that
/// is still closing, holds it.
fn is_busy(error: &anyhow::Error) -> bool {
    #[cfg(windows)]
    if output_wasapi::is_in_use(error) {
        return true;
    }
    // rodio keeps cpal's error as the source of its own, which only Windows looks into, where
    // an exclusive stream of Sonora's own can still be closing
    #[cfg(windows)]
    if error.chain().any(|error| {
        error
            .downcast_ref::<cpal::Error>()
            .is_some_and(|error| error.kind() == cpal::ErrorKind::DeviceBusy)
    }) {
        return true;
    }
    error
        .downcast_ref::<cpal::Error>()
        .is_some_and(|error| error.kind() == cpal::ErrorKind::DeviceBusy)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Route, route};

    #[test]
    fn only_a_sound_server_sink_routes_on_linux() {
        assert_eq!(
            route("pulseaudio:alsa_output.usb-headset.analog-stereo"),
            Some(Route::Sink("alsa_output.usb-headset.analog-stereo".into()))
        );
        assert_eq!(route("alsa:hw:CARD=PCH,DEV=0"), None);
        assert_eq!(route("alsa:default"), None);
        assert_eq!(route("not a device"), None);
    }
}
