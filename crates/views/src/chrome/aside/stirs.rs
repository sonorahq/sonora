//! When anything on a karaoke sheet moves with the song, and when that is only the sweep over the
//! sung words. While nothing moves the sheet sleeps, since every frame would draw what the last
//! one did. While only the sweep does, the sung rows follow the song without the sheet.

use std::time::Duration;

use lyrics::romanize::{Reading, Wording};
use music::LyricsLine;
use ui::{Motion, ease_out_cubic};

use super::verse::{
    Span, background_line_singing, karaoke_tail, line_has_passed, lyrics_parts, own_sung_end,
    pace_limit, primary_karaoke_fade, primary_karaoke_visible, progress_between, sung_stretches,
};

/// How long before a stretch the sheet wakes, which covers a timer firing late. A sheet that is
/// awake draws until it has drawn past the end of the stretch, so it needs no such room there.
const EARLY: Duration = Duration::from_millis(10);

/// How the karaoke of a sheet runs in one reading, which holds until either changes.
pub(super) struct Tempo {
    /// The revision of the sheet and the reading it was worked out for.
    pub(super) of: (u64, Reading),
    /// The fastest the fill may run through the lines, in letters a second.
    pub(super) pace: f32,
    /// The same for the texts under them.
    pub(super) under: f32,
    pub(super) stirs: Stirs,
}

/// When something on the sheet of a song moves, and when it moves as more than the sweep.
pub(super) struct Stirs {
    /// The stretches in which something moves, in order and apart.
    moving: Vec<Span>,
    /// The stretches in which a [`LineState`] changes, as one line takes over from another or
    /// fades out of the lead, in the order they start in.
    turns: Vec<Span>,
}

/// What the sheet does at one position of the song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stir {
    /// Something moves, or is about to.
    Now,
    /// Nothing moves for this long.
    In(Duration),
    /// Nothing moves until the song ends.
    Over,
}

/// What a line of a sheet takes from where the song stands, apart from the sweep over its words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineState {
    /// Whether it is the line being sung.
    pub(super) active: bool,
    /// Whether it is over with its backing vocals, or a later line is being sung.
    pub(super) ended: bool,
    /// Whether its words are drawn as karaoke.
    pub(super) karaoke: bool,
    /// Whether its own words have all been sung.
    pub(super) sung: bool,
    /// The opacity of its sung letters over its own ones.
    pub(super) lit: f32,
    /// How far up its risen letters still stand, from 1 to 0 on the line.
    pub(super) risen: f32,
    /// Whether it is still being sung behind the line that took over from it.
    pub(super) behind: bool,
}

impl LineState {
    /// How `line`, the `index`th of its sheet, stands at `position`, where the song is on the line
    /// `active`.
    pub(super) fn of(
        line: &LyricsLine,
        index: usize,
        active: Option<usize>,
        position: Duration,
    ) -> Self {
        let passed = active.is_some_and(|active| index < active);
        let active = active == Some(index);
        let end = own_sung_end(line);
        let rung_out = end.map_or(1., |end| {
            progress_between(end, end + Motion::Control.span(), position)
        });
        Self {
            active,
            ended: passed || line_has_passed(line, position),
            karaoke: line.worded() && primary_karaoke_visible(line, active, position),
            sung: end.is_some_and(|end| position >= end),
            lit: 1. - primary_karaoke_fade(line, active, position),
            risen: match active {
                true => 1.,
                false => 1. - ease_out_cubic(rung_out),
            },
            behind: background_line_singing(line, active, position),
        }
    }
}

impl Tempo {
    /// Works out how the karaoke of `lines` runs, for the revision and the reading in `of`.
    pub(super) fn new(of: (u64, Reading), lines: &[LyricsLine]) -> Self {
        let reading = of.1;
        let pace = pace_limit(lines, |line| Some(reading.line(line).main));
        let under = pace_limit(lines, |line| reading.line(line).under);
        Self {
            of,
            pace,
            under,
            stirs: Stirs::new(lines, reading, (pace, under)),
        }
    }
}

impl Stirs {
    /// The stretches of `lines` as they are drawn in `reading`, with the pace limits of the lines
    /// and of the texts under them. They may be longer than what moves but never shorter.
    fn new(lines: &[LyricsLine], reading: Reading, (pace, under): (f32, f32)) -> Self {
        let mut spans: Vec<Span> = Vec::new();
        let mut turns: Vec<Span> = Vec::new();
        for line in lines {
            let mut text = |wording: Wording, start: Duration, pace: f32| {
                if let Some(words) = wording.words {
                    let parts = lyrics_parts(wording.text, Some(words));
                    spans.extend(sung_stretches(&parts, start, words, pace));
                }
            };
            let stacked = reading.line(line);
            text(stacked.main, line.start, pace);
            if let Some(wording) = stacked.under {
                text(wording, line.start, under);
            }
            for lane in &line.secondary {
                let stacked = reading.lane(lane);
                text(stacked.main, lane.start, pace);
                if let Some(wording) = stacked.under {
                    text(wording, lane.start, under);
                }
            }
            let own = own_sung_end(line);
            // the line fades from its own end on and is drawn plain once its tail is over
            turns.extend(own.map(|end| (end, end + Motion::Control.span())));
            let moments = [Some(line.start), line.sung_end()]
                .into_iter()
                .chain([own.map(|end| end + karaoke_tail())])
                .chain(
                    line.secondary
                        .iter()
                        .flat_map(|lane| [Some(lane.start), lane.sung_end()]),
                );
            turns.extend(moments.flatten().map(|at| (at, at)));
        }
        // the break after the last line may start only once that line is closed
        let closed = lines.last().and_then(|last| last.end);
        turns.extend(closed.map(|at| (at, at)));
        turns.sort_unstable();
        spans.extend_from_slice(&turns);
        spans.sort_unstable();
        let mut merged: Vec<Span> = Vec::new();
        for (start, end) in spans {
            let start = start.saturating_sub(EARLY);
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        Self {
            moving: merged,
            turns,
        }
    }

    /// Whether nothing but the sweep moves on the sheet from one position to the other, both
    /// included, so the rows drawn at one of them hold at the other.
    pub(super) fn only_sweeps(&self, from: Duration, to: Duration) -> bool {
        let (from, to) = (from.min(to), from.max(to));
        let next = self.turns.partition_point(|&(start, _)| start <= to);
        !self.turns[..next].iter().any(|&(_, end)| end >= from)
    }

    /// What the sheet does at `position`.
    pub(super) fn at(&self, position: Duration) -> Stir {
        let next = self.moving.partition_point(|&(_, end)| end < position);
        match self.moving.get(next) {
            Some(&(start, _)) if start <= position => Stir::Now,
            Some(&(start, _)) => Stir::In(start - position),
            None => Stir::Over,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lyrics::romanize::Reading;
    use music::{LyricsLane, LyricsLine, LyricsWord};

    use super::super::verse::{active_lyrics_row, karaoke_tail, sung_line};
    use super::{LineState, Stir, Stirs, Tempo};

    fn ms(at: u64) -> Duration {
        Duration::from_millis(at)
    }

    fn words(times: &[(u64, u64)]) -> Vec<LyricsWord> {
        let word = |&(start, end): &(u64, u64)| LyricsWord {
            text: "la ".into(),
            start: ms(start),
            end: ms(end),
        };
        times.iter().map(word).collect()
    }

    fn line(start: u64, end: u64, times: &[(u64, u64)]) -> LyricsLine {
        LyricsLine {
            start: ms(start),
            end: Some(ms(end)),
            text: "la ".repeat(times.len()),
            words: Some(words(times)),
            ..Default::default()
        }
    }

    /// A song with a voice behind its first line, a second line that starts over the end of the
    /// first, a long break and a last line that rests between its words.
    fn song() -> Vec<LyricsLine> {
        let lane = LyricsLane {
            start: ms(3000),
            end: Some(ms(4200)),
            text: "la la ".into(),
            words: Some(words(&[(3000, 3400), (3600, 4200)])),
            ..Default::default()
        };
        let mut first = line(1000, 4500, &[(1000, 1400), (1500, 2000)]);
        first.secondary = vec![lane];
        vec![
            first,
            line(4000, 7000, &[(4000, 5000), (5000, 7000)]),
            line(20000, 26000, &[(20000, 20300), (25000, 25300)]),
        ]
    }

    /// Everything the rows of `lines` take from the song at `at` besides the sweep.
    fn states(lines: &[LyricsLine], at: Duration) -> (Option<usize>, Vec<LineState>, Vec<bool>) {
        let total = ms(40000);
        let active = sung_line(lines, at, total);
        let state = |(index, line)| LineState::of(line, index, active, at);
        let lanes = lines.iter().flat_map(|line| &line.secondary);
        (
            active_lyrics_row(lines, at, total),
            lines.iter().enumerate().map(state).collect(),
            lanes
                .flat_map(|lane| [Some(lane.start), lane.sung_end()])
                .map(|moment| moment.is_some_and(|moment| at >= moment))
                .collect(),
        )
    }

    #[test]
    fn a_sheet_sleeps_only_while_its_lines_stand_as_they_are() {
        let lines = song();
        let stirs = Tempo::new((0, Reading::default()), &lines).stirs;
        let mut slept = 0;
        for step in 0..6000 {
            let at = ms(step * 5);
            let Stir::In(wait) = stirs.at(at) else {
                continue;
            };
            slept += 1;
            assert_eq!(states(&lines, at), states(&lines, at + wait), "{at:?}");
        }
        assert!(slept > 2000, "only slept through {slept} of 6000 steps");
    }

    #[test]
    fn rows_follow_the_song_alone_only_while_their_lines_stand_as_they_are() {
        let lines = song();
        let stirs = Tempo::new((0, Reading::default()), &lines).stirs;
        let mut alone = 0;
        // a frame, a late frame and a seek ahead
        for (step, gap) in (0..6000).flat_map(|step| [8, 100, 900].map(|gap| (step, gap))) {
            let (from, to) = (ms(step * 5), ms(step * 5 + gap));
            if stirs.only_sweeps(from, to) {
                alone += 1;
                assert_eq!(
                    states(&lines, from),
                    states(&lines, to),
                    "{from:?} to {to:?}"
                );
            }
        }
        assert!(alone > 9000, "only alone in {alone} of 18000 steps");
    }

    #[test]
    fn a_sheet_is_awake_for_a_voice_behind_a_line_and_for_the_tail_of_a_line() {
        let stirs = Stirs::new(&song(), Reading::default(), (f32::INFINITY, f32::INFINITY));
        // the line above has long been sung when the voice behind it sings
        assert_eq!(stirs.at(ms(3700)), Stir::Now);
        // the last line is drawn plain once its tail is over, which takes one frame more
        let plain = ms(25300) + karaoke_tail();
        assert_eq!(stirs.at(plain), Stir::Now);
        assert_eq!(stirs.at(plain + ms(1)), Stir::Over);
        // and it rests between its words
        assert!(matches!(stirs.at(ms(23000)), Stir::In(_)));
    }
}
