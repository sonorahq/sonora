use std::sync::Arc;
use std::time::Duration;

use music::equalizer::{Curve, EqualizerWriter};
use music::vault::Vault;
use music::{
    Analyzer, Meter, PlaybackConfig, PlaybackEvent, PlaybackEvents, PlaybackFactory, Player, Tuning,
};

/// How often the neutral playback configuration asks an engine for position events.
pub const POSITION_INTERVAL: Duration = Duration::from_millis(500);

/// A started playback engine: its controls and the event stream those controls answer through.
///
/// The two halves are created together and stay owned together, so a host cannot accidentally
/// listen to one engine while driving another. Poll `next` for as long as playback runs; engine
/// outcomes are events, not return values.
pub struct Engine {
    player: Box<dyn Player>,
    events: Box<dyn PlaybackEvents>,
}

impl Engine {
    /// Starts `factory` with `config`.
    pub fn start(factory: &dyn PlaybackFactory, config: PlaybackConfig) -> Self {
        let (player, events) = factory.start(config);
        Self { player, events }
    }

    /// The engine's transport controls.
    pub fn player(&self) -> &dyn Player {
        self.player.as_ref()
    }

    /// The next engine event, or `None` once the engine is gone.
    pub async fn next(&mut self) -> Option<PlaybackEvent> {
        self.events.next().await
    }

    /// Splits the engine back into controls and events for a host that stores them apart.
    pub fn into_parts(self) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        (self.player, self.events)
    }
}

/// A playback configuration with no UI coupling: flat disabled equalizer, normalisation and
/// gapless off, full gain, position events twice a second, and no download vault unless the host
/// passes one.
///
/// The equalizer writer is intentionally not retained. A host that exposes equalizer editing
/// should build its own `PlaybackConfig` and keep the writer beside its settings.
pub fn flat_config(vault: Option<Arc<Vault>>) -> PlaybackConfig {
    let equalizer = EqualizerWriter::new(false, Curve::bands(&[]));
    PlaybackConfig {
        tuning: Tuning::default(),
        position_interval: POSITION_INTERVAL,
        gain: 1.0,
        equalizer: equalizer.reader(),
        meter: Meter::default(),
        analyzer: Analyzer::default(),
        vault,
    }
}
