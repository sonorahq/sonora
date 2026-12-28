//! How a song's waveform is drawn as bars.

/// How much of the height the quiet end of a song's own range keeps once its levels are spread
/// over that range, and how much of the song counts as quieter than that end.
const QUIET: f32 = 0.2;
const QUIET_SHARE: f32 = 0.1;

/// How tall each of `count` bars stands for a song with the loudness `levels` along its length,
/// from 0 to 1. A mastered song sits near full loudness all along, so drawn as it is its waveform
/// is one slab. Spread over its own range it shows where the song rises and falls.
pub fn bars(levels: &[f32], count: usize) -> Vec<f32> {
    if levels.is_empty() {
        return Vec::new();
    }
    let range = range(levels);
    (0..count)
        .map(|bar| spread(level(levels, bar, count), range))
        .collect()
}

/// How loud the song is across bar `bar` of `count`: the loudest of the `levels` that fall on
/// it, so a short peak is not lost between two bars.
fn level(levels: &[f32], bar: usize, count: usize) -> f32 {
    let from = bar * levels.len() / count.max(1);
    let to = ((bar + 1) * levels.len() / count.max(1)).max(from + 1);
    levels
        .get(from..to.min(levels.len()))
        .unwrap_or_default()
        .iter()
        .copied()
        .fold(0., f32::max)
}

/// The range a song's levels are spread over: from the level its quietest tenth stays under up to
/// its loudest.
fn range(levels: &[f32]) -> (f32, f32) {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let low = sorted
        .get((sorted.len() as f32 * QUIET_SHARE) as usize)
        .copied()
        .unwrap_or_default();
    (low, sorted.last().copied().unwrap_or_default())
}

/// How tall `level` draws within a song whose levels span `low` to `high`, as a share of the
/// full height: the range itself fills what is above `QUIET`, and anything quieter shrinks
/// from there towards nothing, so silence still reads as silence.
fn spread(level: f32, (low, high): (f32, f32)) -> f32 {
    if high <= low || level <= 0. {
        return level;
    }
    match level < low {
        true => QUIET * level / low,
        false => QUIET + (1. - QUIET) * (level - low) / (high - low),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loud_song_is_spread_over_its_own_range() {
        let range = (0.8, 1.);
        assert_eq!(spread(1., range), 1.);
        assert_eq!(spread(0.8, range), QUIET);
        assert!((spread(0.4, range) - QUIET / 2.).abs() < f32::EPSILON);
        assert_eq!(spread(0., range), 0.);
        // silence that takes up more of a song than its quiet end is silence all the same
        assert_eq!(bars(&[0., 0., 1.], 3), [0., 0., 1.]);
        // a song of one level has no range to spread over
        assert_eq!(bars(&[0.5; 4], 2), [0.5, 0.5]);
    }

    #[test]
    fn a_bar_takes_the_loudest_level_under_it() {
        let levels = [0.1, 0.9, 0.2, 0.3, 0.5, 0.4];
        let drawn: Vec<f32> = (0..3).map(|bar| level(&levels, bar, 3)).collect();
        assert_eq!(drawn, [0.9, 0.3, 0.5]);
        // more bars than levels repeat a level rather than draw nothing
        assert_eq!(level(&levels, 5, 12), 0.2);
        assert!(bars(&[], 40).is_empty() && bars(&levels, 0).is_empty());
    }
}
