use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

const ENABLED: u16 = 1 << 8;
/// The fixed -2 dB output gain applies even at the lowest tick.
const TRIM: f32 = 0.794_328_2;

/// The switch and amount shared by all outputs, published together for a whole frame.
#[derive(Clone, Debug, Default)]
pub struct SoundEnhancer(Arc<AtomicU16>);

/// One output's coefficients and delay lines, kept across packets of the same stream.
#[derive(Default)]
pub(crate) struct EnhancerStage {
    amount: Option<u8>,
    filters: Filters,
    channels: [Channel; 2],
}

/// A 120 Hz peaking filter, a high shelf and the gain of the stereo difference.
#[derive(Default)]
struct Filters {
    peak: [f32; 3],
    feedback: f32,
    shelf: [f32; 3],
    width: f32,
}

/// Direct form II delay lines for one channel.
#[derive(Default)]
struct Channel {
    peak: [f32; 2],
    shelf: f32,
}

impl SoundEnhancer {
    /// The five equally spaced slider positions, truncated to whole bytes by AppKit.
    pub const STEPS: [u8; 5] = [0, 63, 127, 191, 255];

    /// Mono and stereo use the same filters. The shelf needs a Nyquist frequency above 3 kHz.
    pub fn supports(rate: u32, channels: u16) -> bool {
        matches!(channels, 1 | 2) && rate > 6_000
    }

    pub fn set(&self, enabled: bool, amount: u8) {
        let word = u16::from(amount) | (u16::from(enabled) * ENABLED);
        self.0.store(word, Ordering::Relaxed);
    }

    pub fn enabled(&self) -> bool {
        self.active().is_some()
    }

    pub fn amount(&self) -> u8 {
        self.0.load(Ordering::Relaxed) as u8
    }

    fn active(&self) -> Option<u8> {
        let word = self.0.load(Ordering::Relaxed);
        (word & ENABLED != 0).then_some(word as u8)
    }
}

impl EnhancerStage {
    /// Takes up a new amount without clearing either filter. The caller resets the stage on
    /// format changes and seeks. A rate at or below twice the lowest shelf corner cannot use it.
    pub(crate) fn begin(&mut self, control: &SoundEnhancer, rate: u32, channels: u16) -> bool {
        let Some(amount) = control.active() else {
            if self.amount.take().is_some() {
                self.channels = Default::default();
            }
            return false;
        };
        if !SoundEnhancer::supports(rate, channels) {
            return false;
        }
        if self.amount != Some(amount) {
            self.filters = Filters::new(rate, amount);
            self.amount = Some(amount);
        }
        true
    }

    pub(crate) fn mono(&mut self, sample: f32) -> f32 {
        self.channels[0].filter(&self.filters, sample) * TRIM
    }

    pub(crate) fn stereo(&mut self, left: f32, right: f32) -> [f32; 2] {
        let left = self.channels[0].filter(&self.filters, left);
        let right = self.channels[1].filter(&self.filters, right);
        let side = left - right;
        let width = self.filters.width;
        [
            width.mul_add(side, left) * TRIM,
            (-width).mul_add(side, right) * TRIM,
        ]
    }
}

impl Filters {
    fn new(rate: u32, amount: u8) -> Self {
        if amount == 0 {
            return Self {
                peak: [1., 0., 0.],
                shelf: [1., 0., 0.],
                ..Self::default()
            };
        }

        let strength = f32::from(amount) / 255.;
        let rate = f64::from(rate);
        let angle = |hz: f64| hz / (rate * 0.5) * PI;
        let corner = (rate * 0.136_054_421_8).round().clamp(3000., 6000.);
        let (treble, ratio) = gain(7., strength);
        let slope = (angle(corner) * 0.5).tan().recip() * ratio;
        let (bass, ratio) = gain(8., strength);
        let bandwidth = (angle(60.) * 0.5).tan() * ratio;
        let [b0, b2, feedback] = coefficients(bass, bandwidth);
        Self {
            peak: [b0, (-2. * angle(120.).cos() / (1. + bandwidth)) as f32, b2],
            feedback,
            shelf: coefficients(treble, slope),
            width: (7071. / 10_000.) * strength,
        }
    }
}

impl Channel {
    fn filter(&mut self, filters: &Filters, sample: f32) -> f32 {
        let [x1, x2] = self.peak;
        let [b0, b1, b2] = filters.peak;
        let x = (-b1).mul_add(x1, (-filters.feedback).mul_add(x2, sample));
        let bass = b2.mul_add(x2, b1.mul_add(x1, b0 * x));
        let [b0, b1, a1] = filters.shelf;
        let y = (-a1).mul_add(self.shelf, bass);
        let output = b1.mul_add(self.shelf, b0 * y);
        if !output.is_finite() {
            *self = Self::default();
            return 0.;
        }
        self.peak = [x, x1];
        self.shelf = y;
        output
    }
}

/// The linear gain and the frequency scaling for its half-power point. Below a gain of two
/// the reference power is halfway between unity and the boosted power.
fn gain(db: f64, strength: f32) -> (f64, f64) {
    let gain = 10_f64.powf(db * f64::from(strength) / 20.);
    let ratio = match gain < 2. {
        true => 1.,
        false => (1. - 2. / (gain * gain)).sqrt(),
    };
    (gain, ratio)
}

/// The outer numerator coefficients and the last denominator coefficient of each filter.
fn coefficients(gain: f64, scale: f64) -> [f32; 3] {
    let divisor = 1. + scale;
    [
        (gain.mul_add(scale, 1.) / divisor) as f32,
        ((-gain).mul_add(scale, 1.) / divisor) as f32,
        ((1. - scale) / divisor) as f32,
    ]
}
