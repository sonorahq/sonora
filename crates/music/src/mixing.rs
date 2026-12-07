//! A provider's mix metadata for the canonical order of a playlist.

use std::collections::BTreeMap;

/// A playlist's mix and its transitions, keyed by the outgoing item's zero-based position.
#[derive(Debug, Default)]
pub struct PlaylistMix {
    pub enabled: bool,
    pub allows_custom: bool,
    pub revision: Option<Vec<u8>>,
    pub transitions: BTreeMap<u32, Transition>,
}

/// The mix between one playlist item and the one immediately after it.
#[derive(Debug, PartialEq)]
pub enum Transition {
    /// The provider chooses the transition, sometimes returning its computed recipe.
    Auto(Option<Recipe>),
    Custom {
        preset: Option<Preset>,
        overlap: Option<Overlap>,
    },
    NotMixable,
}

/// The known parts of a provider's transition recipe.
#[derive(Debug, PartialEq)]
pub struct Recipe {
    pub preset: Option<Preset>,
    pub overlap: Option<Overlap>,
}

/// A transition's timing in both tracks and optional beat alignment.
#[derive(Debug, PartialEq)]
pub struct Overlap {
    pub start_a_ms: i32,
    pub start_b_ms: i32,
    pub duration_ms: i32,
    pub speed_a: Option<f32>,
    pub speed_b: Option<f32>,
    pub duration_bars: Option<i32>,
    pub beatmatched: bool,
    pub bpm_a: f32,
    pub bpm_b: f32,
    pub item_speed_a: f64,
    pub item_speed_b: f64,
}

/// A named transition preset and the way it blends the tracks.
#[derive(Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: PresetId,
    pub kind: PresetKind,
}

/// Presets the UI can name, plus ids that have no label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetId {
    None,
    SimpleFade,
    EqSwap,
    BassSwap,
    BassSwapFilterIn,
    SimpleCut,
    BassSwapLowPassFilterIn,
    Dissolve,
    Surge,
    Afterglow,
    Other(i32),
}

/// The basic blend a preset applies.
#[derive(Debug, PartialEq, Eq)]
pub enum PresetKind {
    Unspecified,
    Fade,
    Cut,
    BeatmatchedFade,
    BeatmatchedCut,
    Other(i32),
}
