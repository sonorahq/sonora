//! What the equalizer screen shows of the sound on its way out: the spectrum of the music ahead
//! of the equalizer, the signal path from the track to the device, and the output meter. Nothing
//! is analysed or read unless a screen holds a watch.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::prelude::*;
use gpui::{Context, Entity, Subscription, Task};
use logic::signal::{Equalizing, SignalPath};
use music::{Level, SoundEnhancer};

use crate::{Equalizer, Outputs, Playback, PlaybackState};

/// How often the spectrum is read while watched, about sixty times a second. The analysis moves
/// on every 32nd of its window, about 11 ms at 48 kHz, so every read has something new.
const SPECTRUM_TICK: Duration = Duration::from_millis(16);
/// How many spectrum ticks pass between two reads of the output meter: every one, so the meter
/// moves as smoothly as the spectrum.
const METER_EVERY: u32 = 1;
/// How long a watch keeps reading once nothing plays: past the meter's peak hold and its fall
/// from full scale to the floor, and past the clip warning's hold, after which no read moves
/// anything and the watch rests until playback changes.
const QUIET: Duration = Duration::from_secs(5);

/// The spectrum heard ahead of the equalizer, the signal path and the output meter, read while a
/// screen holds the one watch `watch` returns.
pub struct Signal {
    playback: Entity<Playback>,
    outputs: Entity<Outputs>,
    equalizer: Entity<Equalizer>,
    /// The latest levels, `None` while nothing is loaded or before a window has filled.
    levels: Option<Vec<Level>>,
    path: Option<SignalPath>,
    /// Alive while a watch task or a `Following` is held, so the path is read only then. Every
    /// holder shares the one `Arc`, so the path stops being read only once the last lets go.
    watched: Weak<()>,
    /// Wakes the watches resting while nothing plays, sent on the next change of playback.
    resting: Vec<oneshot::Sender<()>>,
    _subscriptions: [Subscription; 3],
}

/// Keeps the signal path read for as long as it is held, without the spectrum or the meter.
pub struct Following {
    _held: Arc<()>,
}

impl Signal {
    /// Reads the signal path again whenever playback, the outputs or the equalizer change while
    /// a watch is held.
    pub fn new(
        playback: Entity<Playback>,
        outputs: Entity<Outputs>,
        equalizer: Entity<Equalizer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe(&playback, |this, _, cx| {
                for rest in this.resting.drain(..) {
                    rest.send(()).ok();
                }
                this.follow_path(cx);
            }),
            cx.observe(&outputs, |this, _, cx| this.follow_path(cx)),
            cx.observe(&equalizer, |this, _, cx| this.follow_path(cx)),
        ];
        Self {
            playback,
            outputs,
            equalizer,
            levels: None,
            path: None,
            watched: Weak::new(),
            resting: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The signal path as last read, while a screen watches it and a track is loaded.
    pub fn path(&self) -> Option<&SignalPath> {
        self.path.as_ref()
    }

    /// The spectrum ahead of the equalizer, in dBFS, while a track is loaded and watched.
    pub fn levels(&self) -> Option<&[Level]> {
        self.levels.as_deref()
    }

    /// Analyses the music ahead of the equalizer, reads the output meter and follows the signal
    /// path for as long as the returned task is held. The spectrum and the meter start afresh,
    /// and everything stops with the task. While nothing plays the reads stop once the meter has
    /// fallen, and start again as playback changes.
    pub fn watch(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let watch = Arc::new(self.playback.read(cx).analyzer().watch());
        let held = self.hold();
        self.levels = None;
        self.equalizer
            .update(cx, |equalizer, cx| equalizer.reset_meter(cx));
        self.read_path(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _held = held;
            let mut quiet: Option<Instant> = None;
            for tick in (1..=METER_EVERY).cycle() {
                cx.background_executor().timer(SPECTRUM_TICK).await;
                let reading = watch.clone();
                let levels = cx.background_spawn(async move { reading.read() }).await;
                let Ok(playing) = this.update(cx, |this, cx| {
                    this.show(levels, cx);
                    if tick == METER_EVERY {
                        this.equalizer
                            .update(cx, |equalizer, cx| equalizer.read_meter(cx));
                    }
                    this.playing(cx)
                }) else {
                    break;
                };
                if playing {
                    quiet = None;
                    continue;
                }
                let now = Instant::now();
                if now.duration_since(*quiet.get_or_insert(now)) < QUIET {
                    continue;
                }
                let (wake, woken) = oneshot::channel();
                if this.update(cx, |this, _| this.resting.push(wake)).is_err() {
                    break;
                }
                // A dropped sender wakes it too, which only costs one more quiet stretch.
                woken.await.ok();
                quiet = None;
            }
        })
    }

    /// Whether something plays or is about to, which is when a read can find the sound moving.
    fn playing(&self, cx: &Context<Self>) -> bool {
        matches!(
            self.playback.read(cx).state(),
            PlaybackState::Playing | PlaybackState::Loading
        )
    }

    /// Follows the signal path alone for as long as the returned guard is held, for a screen that
    /// shows where the sound goes but not how loud it is.
    pub fn follow(&mut self, cx: &mut Context<Self>) -> Following {
        let held = self.hold();
        self.read_path(cx);
        Following { _held: held }
    }

    /// The one `Arc` every watch and follower holds, made afresh when none is held.
    fn hold(&mut self) -> Arc<()> {
        self.watched.upgrade().unwrap_or_else(|| {
            let held = Arc::new(());
            self.watched = Arc::downgrade(&held);
            held
        })
    }

    /// Reads the signal path after a change, while a watch is held.
    fn follow_path(&mut self, cx: &mut Context<Self>) {
        if self.watched.strong_count() > 0 {
            self.read_path(cx);
        }
    }

    fn read_path(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let outputs = self.outputs.read(cx);
        let eq = self.equalizer.read(cx);
        let path = playback.track_signal().map(|track| {
            // a track its engine plays to the system itself never reaches the stream
            let direct = track.is_some_and(|track| track.direct);
            let stream = outputs.current().filter(|_| !direct).cloned();
            let equalizer = (eq.enabled() && !direct).then(|| Equalizing {
                preamp_db: eq.preamp_db(),
                passes_through: stream
                    .as_ref()
                    .is_some_and(|stream| eq.played().passes_through(stream.format.rate)),
            });
            SignalPath {
                track: track.cloned(),
                equalizer,
                enhancer: track
                    .filter(|_| !direct && playback.sound_enhancer())
                    .filter(|track| {
                        let rate = stream.as_ref().map_or(track.rate, |s| s.format.rate);
                        SoundEnhancer::supports(rate, track.channels)
                    })
                    .map(|_| playback.sound_enhancer_amount()),
                level: playback.volume(),
                volume: playback.volume_gain(),
                stream,
            }
        });
        if path != self.path {
            self.path = path;
            cx.notify();
        }
    }

    /// Takes in a read, cleared while nothing is loaded.
    fn show(&mut self, levels: Option<Vec<Level>>, cx: &mut Context<Self>) {
        let loaded = matches!(
            self.playback.read(cx).state(),
            PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Loading
        );
        let levels = levels.filter(|_| loaded);
        if levels != self.levels {
            self.levels = levels;
            cx.notify();
        }
    }
}
