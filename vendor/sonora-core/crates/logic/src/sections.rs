//! The sections of a track that hold no music, such as a sponsor read in a video, and how playback
//! passes over them.

use std::time::Duration;

use music::SkipSegment;

/// A skipped section starting this close to zero still opens the track.
const OPENING: Duration = Duration::from_secs(1);

/// The sections marked on the track that plays. Only the ones measured on a recording as long as
/// the track count, since a section of another cut would take music away.
#[derive(Default)]
pub struct Sections {
    segments: Vec<SkipSegment>,
    /// The last attempted skip, until the engine confirms it landed outside that section.
    skipped: Option<usize>,
}

impl Sections {
    /// Takes in the sections of the track that plays.
    pub fn put(&mut self, segments: Vec<SkipSegment>) {
        self.segments = segments;
    }

    /// Forgets the sections and the last skip, for a track that went.
    pub fn clear(&mut self) {
        self.segments.clear();
        self.skipped = None;
    }

    /// The parts of a track `duration` long that are skipped, as fractions of it, with the ones
    /// that touch merged.
    pub fn ranges(&self, duration: Duration) -> Vec<(f32, f32)> {
        let mut ranges: Vec<(f32, f32)> = Vec::new();
        for segment in self
            .segments
            .iter()
            .filter(|segment| segment.matches_duration(duration))
        {
            let start = (segment.start.as_secs_f64() / duration.as_secs_f64()).clamp(0., 1.) as f32;
            let end = (segment.end.as_secs_f64() / duration.as_secs_f64()).clamp(0., 1.) as f32;
            if end <= start {
                continue;
            }
            if let Some(last) = ranges.last_mut()
                && start <= last.1
            {
                last.1 = last.1.max(end);
            } else {
                ranges.push((start, end));
            }
        }
        ranges
    }

    /// Where the music starts in a track `duration` long that a skipped section opens. `None` for
    /// a track that opens with music.
    pub fn lead_in(&self, duration: Duration) -> Option<Duration> {
        // Join only touching sections, as `skip` does, so a restart drops no music.
        let mut end: Option<Duration> = None;
        for segment in self
            .segments
            .iter()
            .filter(|segment| segment.matches_duration(duration))
        {
            if segment.start > end.unwrap_or(OPENING) {
                break;
            }
            end = Some(end.map_or(segment.end, |end| end.max(segment.end)));
        }
        end.map(|end| end.min(duration))
    }

    /// Where to seek from `at` in a track `duration` long when a section holds it. The sections
    /// stay for a replay, but each skip is given once until [`Sections::seeked`] says it landed.
    pub fn skip(&mut self, at: Duration, duration: Duration) -> Option<Duration> {
        let index = self.segments.iter().position(|segment| {
            segment.matches_duration(duration) && at >= segment.start && at < segment.end
        })?;
        if self.skipped == Some(index) {
            return None;
        }
        let segment = self.segments[index];
        // Join only sections matching this recording, even when categories overlap.
        let mut end = segment.end;
        for next in &self.segments[index + 1..] {
            if next.start > end {
                break;
            }
            if next.matches_duration(duration) {
                end = end.max(next.end);
            }
        }
        let end = end.min(duration);
        if end <= at {
            return None;
        }
        self.skipped = Some(index);
        Some(end)
    }

    /// Notes that a seek landed at `at`, which lets the last skipped section be skipped again
    /// once playback is outside it.
    pub fn seeked(&mut self, at: Duration) {
        if let Some(segment) = self.skipped.and_then(|index| self.segments.get(index))
            && (at < segment.start || at >= segment.end)
        {
            self.skipped = None;
        }
    }
}
