//! Read access to the active playback engine's spectrum for the mobile players.

use std::sync::{Arc, Mutex, PoisonError};

use music::Listening;

use crate::{Sonora, player::Handle};

/// One spectrum frame with one band set per channel, or empty lanes without an analyzer.
#[derive(Default, uniffi::Record)]
pub struct SpectrumFrame {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

/// Starts listening on the first read and follows changes of engine until the view drops it.
#[derive(uniffi::Object)]
pub struct SpectrumFeed {
    player: Handle,
    listening: Mutex<Option<(u64, Listening)>>,
}

#[uniffi::export]
impl SpectrumFeed {
    /// Reads the bands already published by the analyzer thread.
    pub fn frame(&self) -> SpectrumFrame {
        let mut listening = self
            .listening
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some((generation, spectrum)) = self.player.spectrum() else {
            *listening = None;
            return SpectrumFrame::default();
        };
        if listening
            .as_ref()
            .is_none_or(|(current, _)| *current != generation)
        {
            *listening = Some((generation, spectrum.listen()));
        }
        SpectrumFrame {
            left: spectrum.left(),
            right: spectrum.right(),
        }
    }
}

#[uniffi::export]
impl Sonora {
    /// Makes a spectrum reader for a visible player view. Drop it when that view stops drawing.
    pub fn spectrum_feed(&self) -> Arc<SpectrumFeed> {
        Arc::new(SpectrumFeed {
            player: self.player.clone(),
            listening: Mutex::default(),
        })
    }
}
