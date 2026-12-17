//! A provider's mix metadata for the canonical order of a playlist.

use std::collections::BTreeMap;

use crate::TrackId;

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

/// Two neighboring occurrences, identified in a particular playlist revision.
#[derive(Clone, Debug)]
pub struct TransitionPair {
    pub outgoing: u32,
    pub revision: Vec<u8>,
}

/// The analysis and initial editable values of one playlist transition.
pub struct TransitionAnalysis {
    pub tracks: [TrackAnalysis; 2],
    pub initial: TransitionDraft,
}

/// Tempo, key, waveform and beat grid for the playable version of one song.
pub struct TrackAnalysis {
    pub playable: TrackId,
    pub bpm: f64,
    pub key: Option<MusicalKey>,
    pub beats_per_bar: u32,
    pub beats: Vec<Beat>,
    pub waveform: Waveform,
    pub beats_hash: String,
}

/// The musical key and its Camelot badge, with an optional service-supplied RGB color.
pub struct MusicalKey {
    pub name: String,
    pub camelot: String,
    pub color: Option<[u8; 3]>,
}

/// A beat on the playable track's timeline.
#[derive(Clone, Copy)]
pub struct Beat {
    pub at_ms: u32,
    pub downbeat: bool,
}

/// Three aligned frequency bands, scaled together to the full range of a byte.
pub struct Waveform {
    pub period_ms: u32,
    pub bands: [Vec<u8>; 3],
}

impl Waveform {
    /// The length of the actual audio, which can differ from its catalogue duration.
    pub fn duration_ms(&self) -> u32 {
        self.period_ms.saturating_mul(self.bands[0].len() as u32)
    }
}

/// The three presets the editor can set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DraftPreset {
    Auto,
    Fade,
    Cut,
}

/// The overlap lengths available in the editor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Bars {
    One = 1,
    Two = 2,
    Four = 4,
    Eight = 8,
}

impl Bars {
    pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Four, Self::Eight];

    /// The nearest supported setting to a bar count held in an existing recipe.
    pub fn nearest(count: u32) -> Self {
        Self::ALL
            .into_iter()
            .min_by_key(|bars| (*bars as u32).abs_diff(count))
            .unwrap_or(Self::Two)
    }
}

/// The editable alignment of an outgoing song with an incoming one, in milliseconds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TransitionDraft {
    pub preset: DraftPreset,
    pub beatmatch: bool,
    pub bars: Bars,
    pub start_a_ms: u32,
    pub start_b_ms: u32,
}

impl TrackAnalysis {
    /// The duration of the specified bars at this track's tempo.
    pub fn bars_ms(&self, bars: Bars) -> u32 {
        (f64::from(bars as u32) * f64::from(self.beats_per_bar) * 60_000. / self.bpm).round() as u32
    }

    /// The final downbeat from which an overlap fits, or the start of the track.
    pub fn last_start(&self, duration_ms: u32) -> u32 {
        let latest = self.waveform.duration_ms().saturating_sub(duration_ms);
        self.beats
            .iter()
            .rev()
            .find(|beat| beat.downbeat && beat.at_ms <= latest)
            .map_or(0, |beat| beat.at_ms)
    }

    /// Snaps a pointer edit to the closest feasible downbeat or 10 ms step.
    pub fn snap_start(&self, at_ms: i64, duration_ms: u32, beatmatch: bool) -> u32 {
        let end = self.waveform.duration_ms().saturating_sub(duration_ms);
        let at = at_ms.clamp(0, i64::from(end)) as u32;
        if beatmatch {
            return self
                .beats
                .iter()
                .filter(|beat| beat.downbeat && beat.at_ms <= end)
                .min_by_key(|beat| beat.at_ms.abs_diff(at))
                .map_or(0, |beat| beat.at_ms);
        }
        (at.saturating_add(5) / 10).min(end / 10) * 10
    }

    /// Moves a keyboard edit by one beat or one bar in the selected direction.
    pub fn step_start(&self, at: u32, duration_ms: u32, forward: bool, bar: bool) -> u32 {
        let end = self.waveform.duration_ms().saturating_sub(duration_ms);
        let count = if bar { self.beats_per_bar as usize } else { 1 };
        let split = self.beats.partition_point(|beat| {
            if forward {
                beat.at_ms <= at
            } else {
                beat.at_ms < at
            }
        });
        if forward {
            self.beats[split..]
                .iter()
                .take_while(|beat| beat.at_ms <= end)
                .take(count)
                .last()
                .map_or(at, |beat| beat.at_ms)
        } else {
            self.beats[..split]
                .iter()
                .rev()
                .take(count)
                .next_back()
                .map_or(at, |beat| beat.at_ms)
        }
    }
}

impl TransitionDraft {
    /// Proposes a two-bar overlap between the last usable downbeat of A and the first of B.
    pub fn propose(a: &TrackAnalysis, b: &TrackAnalysis) -> Self {
        let bars = Bars::Two;
        let duration = a.bars_ms(bars);
        Self {
            preset: DraftPreset::Auto,
            beatmatch: true,
            bars,
            start_a_ms: a.last_start(duration),
            start_b_ms: b.snap_start(0, duration, true),
        }
    }

    /// Validates that both aligned regions can play the whole overlap.
    pub fn fits(self, tracks: &[TrackAnalysis; 2]) -> bool {
        let duration = tracks[0].bars_ms(self.bars);
        duration > 0
            && tracks
                .iter()
                .zip([self.start_a_ms, self.start_b_ms])
                .all(|(track, at)| {
                    u32::checked_add(at, duration)
                        .is_some_and(|end| end <= track.waveform.duration_ms())
                })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analysis(beats: &[u32]) -> TrackAnalysis {
        TrackAnalysis {
            playable: TrackId::Provider("track".to_owned()),
            bpm: 120.,
            key: None,
            beats_per_bar: 4,
            beats: beats
                .iter()
                .enumerate()
                .map(|(index, at)| Beat {
                    at_ms: *at,
                    downbeat: index % 4 == 0,
                })
                .collect(),
            waveform: Waveform {
                period_ms: 20,
                bands: std::array::from_fn(|_| vec![0; 500]),
            },
            beats_hash: String::new(),
        }
    }

    #[test]
    fn chooses_only_downbeats_that_leave_room_for_the_overlap() {
        let a = analysis(&[
            50, 550, 1050, 1550, 2050, 2550, 3050, 3550, 4050, 4550, 5050, 5550, 6050,
        ]);
        let b = analysis(&[120, 620, 1120, 1620, 2120, 2620, 3120, 3620, 4120]);
        let draft = TransitionDraft::propose(&a, &b);
        let duration = a.bars_ms(draft.bars);
        assert_eq!(
            (duration, draft.start_a_ms, draft.start_b_ms),
            (4000, 4050, 120)
        );
        assert_eq!(b.snap_start(2000, duration, true), 2120);
        assert_eq!(b.snap_start(2017, duration, false), 2020);
        assert_eq!(b.step_start(120, duration, true, true), 2120);
        assert_eq!(b.step_start(2120, duration, false, false), 1620);
        assert!(draft.fits(&[a, b]));
    }
}
