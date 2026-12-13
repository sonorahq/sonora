//! WASAPI's exclusive mode, which is what "Direct to hardware" means on Windows. While Sonora's
//! stream is open on a device no other app can play through it, and Windows neither mixes nor
//! converts what Sonora writes, so the driver gets the samples at the rate and depth Sonora picks.
//!
//! cpal 0.18 opens every WASAPI stream shared, so this opens the endpoint itself and runs its own
//! event-driven render thread, which pulls from a rodio mixer as a cpal stream would. Every COM
//! object lives on that thread, which opens the device and hands back what it settled on.

use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use anyhow::{Context as _, Result, anyhow};
use rodio::mixer::{Mixer, MixerSource};
use windows::Win32::Foundation::{CloseHandle, HANDLE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_ERROR, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
    AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_SHAREMODE_EXCLUSIVE,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, INFINITE,
    SetEvent, WaitForMultipleObjects,
};
use windows::core::{HRESULT, HSTRING, w};

use super::{BUFFER_FRAMES, BUFFERS, Format, Sample, rate_scale};

/// The rates probed for exclusive mode, from the lowest any music is published at to the highest
/// a DAC commonly takes.
const RATES: [u32; 9] = [
    32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000,
];

/// Exclusive streams open in stereo. A device that only takes more channels is played shared.
const CHANNELS: u16 = 2;

/// How long the render thread waits for the device to ask for more sound before it counts the
/// stream as failed, in milliseconds.
const EVENT_TIMEOUT: u32 = 2_000;

/// What one hundred nanoseconds, WASAPI's unit of time, make a second.
const UNITS_PER_SECOND: f64 = 10_000_000.;

/// How a sample is laid out in the device's buffer, best first. Each is tried at the device's own
/// rate, and the first the driver takes is the one every rate is offered in.
const LAYOUTS: [Layout; 5] = [
    Layout::Int32,
    Layout::Int24In32,
    Layout::Int24,
    Layout::Float32,
    Layout::Int16,
];

/// One stream open exclusively on a WASAPI endpoint. Dropping it stops the render thread and
/// lets the device go before the drop returns, so the device can be opened again at once.
pub(crate) struct Exclusive {
    mixer: Mixer,
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
    format: Format,
    buffer: u32,
    rates: Vec<u32>,
    buffers: Vec<u32>,
    own: u32,
}

/// What the render thread and the stream's owner share.
struct Control {
    /// Whether the device should run. The render thread starts and stops it to match.
    playing: AtomicBool,
    /// Set once the owner lets the stream go.
    quit: AtomicBool,
    /// Wakes the render thread to look at `playing` and `quit` again.
    wake: Event,
}

/// A Win32 event, closed when dropped. Events are kernel objects any thread may signal.
struct Event(HANDLE);

// SAFETY: an event handle may be waited on and signalled from any thread.
unsafe impl Send for Event {}
// SAFETY: as above, every use of the handle is a thread-safe kernel call.
unsafe impl Sync for Event {}

/// What the render thread settled on when it opened the device.
struct Negotiated {
    layout: Layout,
    rate: u32,
    /// The device's buffer, which the thread fills whole on every event, in frames.
    frames: u32,
    rates: Vec<u32>,
    /// The rate Windows runs the device at when it is shared.
    own: u32,
    /// The shortest buffer the device takes, in frames at `rate`.
    min_frames: u32,
}

/// An open audio client with what it plays in, as `open_client` leaves it for the render loop.
struct Client {
    audio: IAudioClient,
    render: IAudioRenderClient,
    negotiated: Negotiated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Int32,
    /// 24 valid bits in a 32-bit container, left-justified.
    Int24In32,
    /// 24 bits packed in three bytes.
    Int24,
    Float32,
    Int16,
}

impl Exclusive {
    /// Opens the endpoint with WASAPI id `endpoint` exclusively, at `wanted` when the device takes
    /// it and otherwise at the rate Windows runs it at, with a buffer of `buffer` frames or the
    /// default for that rate. `failed` is set when the stream breaks while it runs, such as when
    /// the device is unplugged. The stream starts paused.
    pub(crate) fn open(
        endpoint: &str,
        wanted: Option<u32>,
        buffer: Option<u32>,
        failed: Arc<AtomicBool>,
    ) -> Result<Self> {
        let control = Arc::new(Control {
            playing: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            wake: Event::new()?,
        });
        let (opened_tx, opened_rx) = mpsc::sync_channel(1);
        let (source_tx, source_rx) = mpsc::sync_channel::<MixerSource>(1);
        let endpoint = endpoint.to_owned();
        let thread_control = control.clone();
        let thread = thread::Builder::new()
            .name("output-exclusive".to_owned())
            .spawn(move || {
                run(
                    &endpoint,
                    wanted,
                    buffer,
                    &thread_control,
                    &failed,
                    opened_tx,
                    source_rx,
                );
            })
            .context("cannot start the audio thread")?;
        let negotiated = match opened_rx.recv() {
            Ok(Ok(negotiated)) => negotiated,
            Ok(Err(error)) => {
                thread.join().ok();
                return Err(error);
            }
            Err(_) => {
                thread.join().ok();
                return Err(anyhow!("the audio thread stopped while opening the device"));
            }
        };
        let (mixer, source) = rodio::mixer::mixer(
            NonZero::new(CHANNELS).expect("stereo has channels"),
            NonZero::new(negotiated.rate).context("the device runs at no rate")?,
        );
        source_tx.send(source).ok();
        let scale = rate_scale(negotiated.rate);
        let mut buffers: Vec<u32> = BUFFERS
            .into_iter()
            .map(|frames| frames * scale)
            .filter(|frames| *frames >= negotiated.min_frames)
            .collect();
        if !buffers.contains(&negotiated.frames) {
            buffers.push(negotiated.frames);
            buffers.sort_unstable();
        }
        Ok(Self {
            mixer,
            control,
            thread: Some(thread),
            format: Format {
                rate: negotiated.rate,
                channels: CHANNELS,
                sample: negotiated.layout.sample(),
            },
            buffer: negotiated.frames,
            rates: negotiated.rates,
            buffers,
            own: negotiated.own,
        })
    }

    pub(crate) fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    pub(crate) fn format(&self) -> Format {
        self.format
    }

    /// The device's buffer, in frames.
    pub(crate) fn buffer(&self) -> u32 {
        self.buffer
    }

    /// The rates the device takes exclusively in the stream's sample layout, lowest first.
    pub(crate) fn rates(&self) -> &[u32] {
        &self.rates
    }

    /// The buffers the device can be opened with at the stream's rate, lowest first.
    pub(crate) fn buffers(&self) -> &[u32] {
        &self.buffers
    }

    /// The rate Windows runs the device at when it is shared, which the stream opens at when no
    /// other rate is wanted.
    pub(crate) fn own_rate(&self) -> u32 {
        self.own
    }

    pub(crate) fn play(&self) {
        self.control.set_playing(true);
    }

    pub(crate) fn pause(&self) {
        self.control.set_playing(false);
    }
}

impl Drop for Exclusive {
    fn drop(&mut self) {
        self.control.quit.store(true, Ordering::Release);
        self.control.wake.signal();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

impl Control {
    fn set_playing(&self, playing: bool) {
        if self.playing.swap(playing, Ordering::AcqRel) != playing {
            self.wake.signal();
        }
    }
}

impl Event {
    /// A new auto-reset event, not signalled.
    fn new() -> Result<Self> {
        // SAFETY: no attributes and no name, which CreateEventW takes as defaults.
        let handle =
            unsafe { CreateEventW(None, false, false, None) }.context("cannot create an event")?;
        Ok(Self(handle))
    }

    fn signal(&self) {
        // SAFETY: the handle is an event this owns until it is dropped.
        if let Err(error) = unsafe { SetEvent(self.0) } {
            log::warn!("output: cannot wake the audio thread: {error}");
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is an event this owns, closed once here.
        unsafe { CloseHandle(self.0) }.ok();
    }
}

impl Layout {
    /// Bits each sample takes in the buffer.
    fn container(self) -> u16 {
        match self {
            Self::Int32 | Self::Int24In32 | Self::Float32 => 32,
            Self::Int24 => 24,
            Self::Int16 => 16,
        }
    }

    /// Bits of each sample that carry sound.
    fn valid(self) -> u16 {
        match self {
            Self::Int32 | Self::Float32 => 32,
            Self::Int24In32 | Self::Int24 => 24,
            Self::Int16 => 16,
        }
    }

    fn sample(self) -> Sample {
        match self {
            Self::Float32 => Sample::Float(32),
            _ => Sample::Integer(self.valid() as u8),
        }
    }

    /// Bytes one frame of stereo takes.
    fn frame_bytes(self) -> usize {
        usize::from(self.container() / 8) * usize::from(CHANNELS)
    }

    /// The format to hand WASAPI for this layout at `rate`.
    fn wave(self, rate: u32) -> WAVEFORMATEXTENSIBLE {
        let block = self.frame_bytes() as u16;
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: CHANNELS,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: self.container(),
                cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: self.valid(),
            },
            dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
            SubFormat: match self {
                Self::Float32 => KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
                _ => KSDATAFORMAT_SUBTYPE_PCM,
            },
        }
    }

    /// Writes `samples` into `out` in this layout, held within full scale. `out` holds exactly
    /// as many samples. Integers scale by a power of two, the way decoders turn them into floats,
    /// so integer sources come back out bit for bit.
    fn write(self, samples: &[f32], out: &mut [u8]) {
        let width = usize::from(self.container() / 8);
        for (sample, out) in samples.iter().zip(out.chunks_exact_mut(width)) {
            let sample = f64::from(sample.clamp(-1., 1.));
            // a cast from a float saturates, which holds full scale at the top
            match self {
                Self::Int32 => {
                    let value = (sample * 2_147_483_648.).round() as i32;
                    out.copy_from_slice(&value.to_le_bytes());
                }
                Self::Int24In32 => {
                    let value = (sample * 8_388_608.).round().min(8_388_607.) as i32;
                    out.copy_from_slice(&(value << 8).to_le_bytes());
                }
                Self::Int24 => {
                    let value = (sample * 8_388_608.).round().min(8_388_607.) as i32;
                    out.copy_from_slice(&value.to_le_bytes()[..3]);
                }
                Self::Float32 => out.copy_from_slice(&(sample as f32).to_le_bytes()),
                Self::Int16 => {
                    let value = (sample * 32_768.).round() as i16;
                    out.copy_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
}

/// The render thread: joins COM's multithreaded apartment, opens the device and reports how,
/// then fills the device's buffer on every event until the owner lets the stream go.
fn run(
    endpoint: &str,
    wanted: Option<u32>,
    buffer: Option<u32>,
    control: &Control,
    failed: &AtomicBool,
    opened: mpsc::SyncSender<Result<Negotiated>>,
    source: mpsc::Receiver<MixerSource>,
) {
    // SAFETY: this thread is new and joins the multithreaded apartment once, leaving it below.
    let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    render(endpoint, wanted, buffer, control, failed, opened, source);
    if entered {
        // SAFETY: every COM object of this thread was dropped inside `render`.
        unsafe { CoUninitialize() };
    }
}

/// Everything `run` does inside the apartment, so every COM object is dropped before it leaves.
fn render(
    endpoint: &str,
    wanted: Option<u32>,
    buffer: Option<u32>,
    control: &Control,
    failed: &AtomicBool,
    opened: mpsc::SyncSender<Result<Negotiated>>,
    source: mpsc::Receiver<MixerSource>,
) {
    let event = match Event::new() {
        Ok(event) => event,
        Err(error) => {
            opened.send(Err(error)).ok();
            return;
        }
    };
    let client = match open_client(endpoint, wanted, buffer, &event) {
        Ok(client) => client,
        Err(error) => {
            opened.send(Err(error)).ok();
            return;
        }
    };
    let Client {
        audio,
        render,
        negotiated,
    } = client;
    let (layout, frames) = (negotiated.layout, negotiated.frames);
    log::info!(
        "output: exclusive on {endpoint} at {} Hz, {:?}, {frames} frames ({:.1} ms)",
        negotiated.rate,
        layout,
        f64::from(frames) * 1_000. / f64::from(negotiated.rate),
    );
    if opened.send(Ok(negotiated)).is_err() {
        return;
    }
    let Ok(mut source) = source.recv() else {
        return;
    };

    let mut task = 0;
    // SAFETY: the task name is a static wide string and `task` outlives the call.
    let mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
    if let Err(error) = &mmcss {
        log::debug!("output: cannot raise the exclusive audio thread: {error}");
    }

    let mut samples = vec![0f32; frames as usize * usize::from(CHANNELS)];
    let mut running = false;
    let outcome = (|| -> Result<()> {
        loop {
            if control.quit.load(Ordering::Acquire) {
                return Ok(());
            }
            let playing = control.playing.load(Ordering::Acquire);
            if playing != running {
                match playing {
                    true => {
                        // SAFETY: the client is initialized and stopped, which Reset needs.
                        unsafe { audio.Reset() }.context("cannot reset the device")?;
                        silence(&render, frames)?;
                        // SAFETY: the client is initialized with its buffer filled.
                        unsafe { audio.Start() }.context("cannot start the device")?;
                    }
                    false => {
                        // SAFETY: the client is initialized and running.
                        unsafe { audio.Stop() }.context("cannot stop the device")?;
                    }
                }
                running = playing;
            }
            let timeout = match running {
                true => EVENT_TIMEOUT,
                false => INFINITE,
            };
            // SAFETY: both handles are events alive for the whole wait.
            let woke =
                unsafe { WaitForMultipleObjects(&[event.0, control.wake.0], false, timeout) };
            match woke {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT => return Err(anyhow!("the device stopped asking for sound")),
                // the owner woke this to look at `playing` and `quit` again
                woke if woke.0 == WAIT_OBJECT_0.0 + 1 => continue,
                _ => {
                    return Err(anyhow::Error::new(windows::core::Error::from_thread())
                        .context("cannot wait for the device"));
                }
            }
            if !running {
                continue;
            }
            for sample in samples.iter_mut() {
                *sample = source.next().unwrap_or(0.);
            }
            // SAFETY: in exclusive event mode the whole buffer is free on every event.
            let data = unsafe { render.GetBuffer(frames) }.context("cannot get the buffer")?;
            // SAFETY: GetBuffer hands out `frames` frames of the stream's layout, writable until
            // ReleaseBuffer below.
            let out = unsafe {
                std::slice::from_raw_parts_mut(data, frames as usize * layout.frame_bytes())
            };
            layout.write(&samples, out);
            // SAFETY: the buffer got from GetBuffer is handed back whole.
            unsafe { render.ReleaseBuffer(frames, 0) }.context("cannot release the buffer")?;
        }
    })();
    if let Err(error) = outcome {
        log::warn!("output: exclusive output failed: {error:#}");
        failed.store(true, Ordering::Release);
    }
    if running {
        // SAFETY: the client is initialized.
        unsafe { audio.Stop() }.ok();
    }
    if let Ok(handle) = mmcss {
        // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread.
        unsafe { AvRevertMmThreadCharacteristics(handle) }.ok();
    }
}

/// Opens the endpoint exclusively for event-driven rendering into `event`, picking the layout,
/// rate and buffer as `Exclusive::open` says.
fn open_client(
    endpoint: &str,
    wanted: Option<u32>,
    buffer: Option<u32>,
    event: &Event,
) -> Result<Client> {
    let audio = activate(endpoint)?;
    // SAFETY: GetMixFormat hands out a format WASAPI allocated, read here and freed below.
    let own = unsafe {
        let format = audio
            .GetMixFormat()
            .context("cannot read the device's format")?;
        let rate = (*format).nSamplesPerSec;
        CoTaskMemFree(Some(format.cast_const().cast()));
        rate
    };
    let layout = LAYOUTS
        .into_iter()
        .find(|layout| supported(&audio, *layout, own))
        .context("the device takes no stereo format exclusively at its own rate")?;
    let mut rates: Vec<u32> = RATES
        .into_iter()
        .filter(|rate| supported(&audio, layout, *rate))
        .collect();
    if !rates.contains(&own) {
        rates.push(own);
        rates.sort_unstable();
    }
    let rate = wanted.filter(|rate| rates.contains(rate)).unwrap_or(own);
    let wave = layout.wave(rate);

    let (mut default, mut minimum) = (0i64, 0i64);
    // SAFETY: both outputs live through the call.
    unsafe { audio.GetDevicePeriod(Some(&mut default), Some(&mut minimum)) }
        .context("cannot read the device's period")?;
    let frames = buffer.unwrap_or_else(|| BUFFER_FRAMES * rate_scale(rate));
    let period = units(frames, rate).max(minimum);

    // a driver that caps the buffer below the one asked for gets its own default period
    let audio = match initialize_aligned(endpoint, audio, &wave, period, rate) {
        Err(error) if has_code(&error, AUDCLNT_E_BUFFER_SIZE_ERROR) && period != default => {
            initialize_aligned(endpoint, activate(endpoint)?, &wave, default, rate)?
        }
        initialized => initialized?,
    };
    // SAFETY: the client is initialized for event callbacks and the event outlives it.
    unsafe { audio.SetEventHandle(event.0) }.context("cannot hand the device its event")?;
    // SAFETY: the client is initialized, which GetService needs.
    let render: IAudioRenderClient =
        unsafe { audio.GetService() }.context("cannot reach the device's buffer")?;
    // SAFETY: the client is initialized.
    let frames = unsafe { audio.GetBufferSize() }.context("cannot read the buffer")?;
    silence(&render, frames)?;
    Ok(Client {
        audio,
        render,
        negotiated: Negotiated {
            layout,
            rate,
            frames,
            rates,
            own,
            min_frames: (minimum as f64 * f64::from(rate) / UNITS_PER_SECOND).ceil() as u32,
        },
    })
}

/// A fresh, uninitialized audio client on the endpoint with WASAPI id `endpoint`.
fn activate(endpoint: &str) -> Result<IAudioClient> {
    // SAFETY: the calling thread is in the multithreaded apartment.
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .context("cannot list audio devices")?;
    // SAFETY: the id is a valid wide string for the call.
    let device = unsafe { devices.GetDevice(&HSTRING::from(endpoint)) }
        .context("the device is not connected")?;
    // SAFETY: no activation parameters, which IAudioClient takes.
    unsafe { device.Activate(CLSCTX_ALL, None) }.context("cannot open the device")
}

/// Initializes `audio` exclusively for event callbacks with a buffer of `period`, in 100 ns units.
fn initialize(
    audio: &IAudioClient,
    wave: &WAVEFORMATEXTENSIBLE,
    period: i64,
) -> windows::core::Result<()> {
    // SAFETY: the format lives through the call, and exclusive event mode takes the buffer
    // duration and the period as the same value.
    unsafe {
        audio.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            period,
            period,
            std::ptr::from_ref(wave).cast(),
            None,
        )
    }
}

/// Initializes `audio` with a buffer of `period`, in 100 ns units, at `rate`. A device that wants
/// the buffer aligned gets the size it names, on a new client, since one that failed to
/// initialize cannot try again. Returns the initialized client.
fn initialize_aligned(
    endpoint: &str,
    audio: IAudioClient,
    wave: &WAVEFORMATEXTENSIBLE,
    period: i64,
    rate: u32,
) -> Result<IAudioClient> {
    let Err(error) = initialize(&audio, wave, period) else {
        return Ok(audio);
    };
    if error.code() != AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
        return Err(explain(error));
    }
    // SAFETY: GetBufferSize reads the aligned size after a failed Initialize, as WASAPI documents
    // for this error.
    let aligned = unsafe { audio.GetBufferSize() }.context("cannot read the buffer")?;
    drop(audio);
    let audio = activate(endpoint)?;
    initialize(&audio, wave, units(aligned, rate)).map_err(explain)?;
    Ok(audio)
}

/// Whether the device takes `layout` at `rate` exclusively.
fn supported(audio: &IAudioClient, layout: Layout, rate: u32) -> bool {
    let wave = layout.wave(rate);
    // SAFETY: the format lives through the call, and exclusive mode takes no closest match.
    let result: HRESULT = unsafe {
        audio.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, (&raw const wave).cast(), None)
    };
    result == S_OK
}

/// Hands the device a buffer of silence, as WASAPI wants before a stream starts.
fn silence(render: &IAudioRenderClient, frames: u32) -> Result<()> {
    // SAFETY: the stream is stopped, so the whole buffer is free, and it is handed back at once.
    unsafe {
        render.GetBuffer(frames).context("cannot get the buffer")?;
        render
            .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
            .context("cannot release the buffer")
    }
}

/// `frames` at `rate` in WASAPI's 100 ns units.
fn units(frames: u32, rate: u32) -> i64 {
    (f64::from(frames) * UNITS_PER_SECOND / f64::from(rate.max(1))).round() as i64
}

/// Says in words why the device would not open exclusively, for the errors someone can act on.
fn explain(error: windows::core::Error) -> anyhow::Error {
    let code = error.code();
    let error = anyhow::Error::new(error);
    match code {
        AUDCLNT_E_DEVICE_IN_USE => error.context("another app is playing on the device"),
        AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED => {
            error.context("the device does not let apps take exclusive control")
        }
        _ => error.context("cannot open the device exclusively"),
    }
}

/// Whether `error` says the device is in use, which a stream of Sonora's own that is still
/// closing causes too.
pub(crate) fn is_in_use(error: &anyhow::Error) -> bool {
    has_code(error, AUDCLNT_E_DEVICE_IN_USE)
}

/// Whether `error` comes from a Windows call that failed with `code`.
fn has_code(error: &anyhow::Error, code: HRESULT) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|error| error.code() == code)
}
