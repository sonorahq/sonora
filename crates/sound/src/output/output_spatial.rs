use std::num::NonZero;
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_av_foundation::{
    AVAudioSpatializationFormats, AVQueuedSampleBufferRendering as _,
    AVQueuedSampleBufferRenderingStatus, AVSampleBufferAudioRenderer,
    AVSampleBufferRenderSynchronizer,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionCreate, CMAudioSampleBufferCreateWithPacketDescriptions, CMBlockBuffer,
    CMFormatDescription, CMSampleBuffer, CMTime, CMTimeRoundingMethod,
};
use objc2_foundation::NSString;
use rodio::mixer::{Mixer, MixerSource, mixer};

use super::{DeviceSelection, NUDGE, is_direct, output_hog};

/// A shared Bluetooth stream that lets macOS offer Spatialize Stereo in Control Center.
pub(super) struct Spatial {
    mixer: Mixer,
    commands: Sender<Command>,
    worker: Option<JoinHandle<()>>,
}

/// Commands are handled between buffers, including when the renderer is paused.
enum Command {
    Play,
    Pause,
    Stop,
}

/// AVFoundation objects stay on the thread which feeds them the mixer's interleaved PCM.
struct Renderer {
    audio: Retained<AVSampleBufferAudioRenderer>,
    clock: Retained<AVSampleBufferRenderSynchronizer>,
    format: CFRetained<CMFormatDescription>,
    rate: i32,
}

impl Spatial {
    /// Leaves direct devices, incompatible formats and devices which failed during playback to cpal.
    pub(super) fn open(
        id: &str,
        config: &cpal::SupportedStreamConfig,
        frames: u32,
        failed: &Arc<AtomicBool>,
    ) -> Option<Self> {
        if !objc2::available!(macos = 12.0)
            || frames == 0
            || frames > config.sample_rate()
            || config.channels() != 2
            || config.sample_format() != cpal::SampleFormat::F32
        {
            return None;
        }
        {
            let selection = DeviceSelection::lock();
            if selection.spatial_failure.as_deref() == Some(id)
                || (selection.chosen_plain() == Some(id)
                    && selection.chosen.as_deref().is_some_and(is_direct))
            {
                return None;
            }
        }
        let device = id.parse::<cpal::DeviceId>().ok()?;
        if !output_hog::bluetooth(device.id()) {
            return None;
        }
        let rate = NonZero::new(config.sample_rate())?;
        let (mixer, source) = mixer(NonZero::new(2).unwrap(), rate);
        let (commands, receiver) = mpsc::channel();
        let (ready, opened) = mpsc::sync_channel(1);
        let failed = failed.clone();
        let worker = thread::Builder::new()
            .name("output-spatial".into())
            .spawn(move || {
                let renderer = match autoreleasepool(|_| Renderer::new(device.id(), rate.get())) {
                    Ok(renderer) => renderer,
                    Err(error) => {
                        log::warn!("output: cannot open AVFoundation, using Core Audio: {error:#}");
                        return;
                    }
                };
                if ready.send(()).is_err() {
                    return;
                }
                if let Err(error) = renderer.run(source, frames, receiver) {
                    log::warn!("output: AVFoundation failed, retrying with Core Audio: {error:#}");
                    DeviceSelection::lock().spatial_failure = Some(device.to_string());
                    failed.store(true, Ordering::Release);
                    NUDGE.wake();
                }
            })
            .ok()?;
        opened.recv().ok()?;
        log::info!("output: using AVFoundation for Spatialize Stereo");
        Some(Self {
            mixer,
            commands,
            worker: Some(worker),
        })
    }

    pub(super) fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    pub(super) fn play(&self) {
        self.commands.send(Command::Play).ok();
    }

    pub(super) fn pause(&self) {
        self.commands.send(Command::Pause).ok();
    }
}

impl Drop for Spatial {
    fn drop(&mut self) {
        self.commands.send(Command::Stop).ok();
        if let Some(worker) = self.worker.take() {
            worker.join().ok();
        }
    }
}

impl Renderer {
    /// Pins the renderer to the same Core Audio device that the output watcher monitors.
    fn new(uid: &str, rate: u32) -> Result<Self> {
        let format = stereo_format(rate)?;
        unsafe {
            let audio = AVSampleBufferAudioRenderer::new();
            audio.setAudioOutputDeviceUniqueID(Some(&NSString::from_str(uid)));
            audio.setAllowedAudioSpatializationFormats(AVAudioSpatializationFormats::MonoAndStereo);
            let clock = AVSampleBufferRenderSynchronizer::new();
            clock.addRenderer(ProtocolObject::from_ref(&*audio));
            clock.setDelaysRateChangeUntilHasSufficientMediaData(false);
            Ok(Self {
                audio,
                clock,
                format,
                rate: rate as i32,
            })
        }
    }

    /// Keeps enough PCM queued for Bluetooth latency even at the smallest hardware buffer size.
    fn run(&self, mut source: MixerSource, frames: u32, commands: Receiver<Command>) -> Result<()> {
        let mut samples = vec![0.0; frames as usize * 2];
        let target = queued_frames(self.rate as u32, frames);
        let frames = i64::from(frames);
        let refill = target - frames;
        loop {
            match commands.recv() {
                Ok(Command::Play) => {}
                Ok(Command::Pause) => continue,
                _ => return Ok(()),
            }
            self.prime(&mut source, &mut samples, target)?;
            let mut next = target;
            let mut restarting = false;
            let mut progress = Instant::now();
            loop {
                let now = unsafe {
                    self.clock
                        .currentTime()
                        .convert_scale(self.rate, CMTimeRoundingMethod::Default)
                        .value
                };
                ensure!(
                    unsafe { self.audio.status() } != AVQueuedSampleBufferRenderingStatus::Failed,
                    "audio renderer stopped"
                );
                ensure!(
                    progress.elapsed() < Duration::from_secs(3),
                    "audio renderer stalled"
                );
                if next < now {
                    ensure!(!restarting, "audio clock kept skipping past queued audio");
                    restarting = true;
                    log::debug!("output: refilling after a late Bluetooth buffer");
                    self.reset();
                    self.prime(&mut source, &mut samples, target)?;
                    next = target;
                } else {
                    while next - now <= refill && unsafe { self.audio.isReadyForMoreMediaData() } {
                        autoreleasepool(|_| self.enqueue(&mut source, &mut samples, next))?;
                        next += frames;
                        restarting = false;
                        progress = Instant::now();
                    }
                }
                let wait = Duration::from_secs_f64(
                    (next - now - refill).clamp(0, frames) as f64 / f64::from(self.rate),
                );
                match commands.recv_timeout(wait.max(Duration::from_millis(1))) {
                    Ok(Command::Play) | Err(RecvTimeoutError::Timeout) => {}
                    Ok(Command::Pause) => break,
                    _ => return Ok(()),
                }
            }
            self.reset();
        }
    }

    /// Starts the clock only once consecutive audio packets cover the entire preroll.
    fn prime(&self, source: &mut MixerSource, samples: &mut [f32], target: i64) -> Result<()> {
        for first in (0..target).step_by(samples.len() / 2) {
            autoreleasepool(|_| self.enqueue(source, samples, first))?;
        }
        unsafe { self.clock.setRate_time(1.0, CMTime::new(0, self.rate)) };
        Ok(())
    }

    /// A mixer without a playing source yields silence until the next source joins.
    fn enqueue(&self, source: &mut MixerSource, samples: &mut [f32], first: i64) -> Result<()> {
        for sample in samples.iter_mut() {
            *sample = source.next().unwrap_or(0.0);
        }
        let buffer = packet(&self.format, samples, first, self.rate)?;
        unsafe { self.audio.enqueueSampleBuffer(&buffer) };
        Ok(())
    }

    /// Discards queued audio before restarting at frame zero or closing the stream.
    fn reset(&self) {
        unsafe {
            self.clock.setRate_time(0.0, CMTime::new(0, self.rate));
            self.audio.flush();
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.reset();
    }
}

/// Keeps 200 ms ahead of the presentation clock plus one whole buffer for the next refill.
pub(super) fn queued_frames(rate: u32, frames: u32) -> i64 {
    let reserve = rate.div_ceil(5).next_multiple_of(frames);
    i64::from(reserve) + i64::from(frames)
}

/// Describes a stereo frame as two packed, native-endian 32-bit floats.
fn stereo_format(rate: u32) -> Result<CFRetained<CMFormatDescription>> {
    let mut format = AudioStreamBasicDescription {
        mSampleRate: f64::from(rate),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: 8,
        mFramesPerPacket: 1,
        mBytesPerFrame: 8,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let mut description = null();
    unsafe {
        let status = CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&mut format),
            0,
            null(),
            0,
            null(),
            None,
            NonNull::from(&mut description),
        );
        ensure!(status == 0, "cannot describe stereo audio ({status})");
        Ok(CFRetained::from_raw(
            NonNull::new(description.cast_mut()).context("missing audio format")?,
        ))
    }
}

/// Copies the mix into Core Media's own storage and timestamps it in frames, without rounding to seconds.
fn packet(
    format: &CMFormatDescription,
    samples: &[f32],
    first: i64,
    rate: i32,
) -> Result<CFRetained<CMSampleBuffer>> {
    let bytes = size_of_val(samples);
    let mut block = null_mut();
    let mut buffer = null_mut();
    unsafe {
        let status = CMBlockBuffer::create_with_memory_block(
            None,
            null_mut(),
            bytes,
            None,
            null(),
            0,
            bytes,
            0,
            NonNull::from(&mut block),
        );
        ensure!(status == 0, "cannot allocate audio block ({status})");
        let block = CFRetained::from_raw(NonNull::new(block).context("missing audio block")?);
        let status =
            CMBlockBuffer::replace_data_bytes(NonNull::from(samples).cast(), &block, 0, bytes);
        ensure!(status == 0, "cannot copy audio block ({status})");
        let status = CMAudioSampleBufferCreateWithPacketDescriptions(
            None,
            Some(&block),
            true,
            None,
            null_mut(),
            format,
            (samples.len() / 2) as isize,
            CMTime::new(first, rate),
            null(),
            NonNull::from(&mut buffer),
        );
        ensure!(status == 0, "cannot package audio block ({status})");
        Ok(CFRetained::from_raw(
            NonNull::new(buffer).context("missing audio buffer")?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_direct_devices_retires_the_shared_stream_opened_during_selection() {
        let mut selection = DeviceSelection::new();
        assert!(!selection.choose(Some("coreaudio:first".into())));
        assert!(selection.choose(Some("direct:coreaudio:first".into())));
        assert!(selection.choose(Some("direct:coreaudio:second".into())));
        assert!(!selection.choose(Some("direct:coreaudio:second".into())));
        assert!(selection.choose(None));
    }

    #[test]
    fn failed_spatial_output_allows_core_audio_and_retries_on_reconnect() {
        let mut selection = DeviceSelection::new();
        let id = "coreaudio:headphones";
        selection.spatial_failure = Some(id.into());
        assert!(!selection.has_failed(id));
        selection.forget(&["coreaudio:speakers".into()]);
        assert_eq!(selection.failed_ids(), [id]);
        selection.forget(&[id.into()]);
        assert!(selection.spatial_failure.is_none());
    }

    #[test]
    fn bluetooth_reserve_survives_a_slow_refill_at_every_buffer_size() {
        for rate in [44_100, 48_000] {
            for frames in super::super::BUFFERS {
                let queued = queued_frames(rate, frames);
                let remaining = queued - i64::from(frames) - i64::from(rate) * 150 / 1000;
                assert!(remaining >= i64::from(rate) / 20);
                assert_eq!(queued % i64::from(frames), 0);
                assert!(queued < i64::from(rate) / 2);
            }
        }
    }

    #[test]
    fn queued_pcm_owns_both_channels_and_counts_frames_at_the_device_rate() {
        for rate in [44_100, 48_000] {
            let format = stereo_format(rate).unwrap();
            let mut samples = [0.25, -0.5, 0.75, -1.0];
            let expected = samples;
            let buffer = packet(&format, &samples, 12345, rate as i32).unwrap();
            samples.fill(0.);
            unsafe {
                assert_eq!(buffer.num_samples(), 2);
                let start = buffer.presentation_time_stamp();
                assert_eq!({ start.value }, 12345);
                assert_eq!(start.timescale, rate as i32);
                assert!((buffer.duration().seconds() * f64::from(rate) - 2.).abs() < 1e-6);
                let data = buffer.data_buffer().unwrap();
                assert_eq!(
                    data.copy_data_bytes(
                        0,
                        size_of_val(&samples),
                        NonNull::from(&mut samples).cast()
                    ),
                    0
                );
            }
            assert_eq!(samples, expected);
        }
    }
}
