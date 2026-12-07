//! How the verses of a lyrics sheet are drawn: the karaoke fill, the glow and swell of sung
//! words, the lanes beside a verse and the timing that decides which line is sung.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;

use gpui::prelude::*;

use gpui::{
    Bounds, Div, FontWeight, Pixels, Point, ScrollHandle, SharedString, Size, SpringConfig,
    TextShadow, Window, div, ease_in_out, px, relative, size, svg,
};
use i18n::t;
use music::Voice;
use state::RomanizationScripts;
use ui::{Motion, Motioned as _, Springs, Text, Vacancy, ease_out_expo, mix, snapped};
use unicode_bidi::{BidiClass, Direction};

use crate::shared::{effects, quiet};

use super::sheet::{
    AHEAD, BLUR, CreditLines, HAZE_LEAST, INSTRUMENTAL_BREAK, PAST, PIN, Sung, VEIL, VERSE_PADDING,
    VERSE_SIDE_PADDING, VerseLook,
};

const HAZE: f32 = 0.45;
/// How wide the soft edge of the karaoke fill is, relative to the verse size.
const REVEAL: f32 = 1.2;
const ACTIVE_VERSE_GROWTH: Pixels = px(2.);
const FULLSCREEN_VERSE_GROWTH: Pixels = px(3.);
/// Space between phrases, relative to the resting verse size.
const VERSE_GAP: f32 = 0.6;
// The largest window fullscreen lyrics keep their own size in. A larger one grows them by its
// share of this one, so a verse keeps its size relative to the window.
const LYRICS_FRAME: Size<Pixels> = size(px(1152.), px(648.));
// the most a large window grows fullscreen lyrics by
const LYRICS_FRAME_MOST: f32 = 2.;
// The first row's physical spring. Rows farther along the viewport keep the same damping ratio but
// use a lower natural frequency, producing the cascading iMessage-like settle.
const LAG_STAGGER: f32 = 0.35;
/// The step a row's blur is rounded to. Neighbouring rows that land on the same step share one
/// offscreen layer in the renderer, where each distinct blur costs a layer of its own.
const HAZE_STEP: Pixels = px(0.25);
const LANDING: f32 = 0.2;
/// How far a sung letter of a karaoke verse stands above its line, relative to the verse size.
const LETTER_RISE: f32 = 0.07;
/// The shortest time, in seconds, a word takes to rise. A word starts its rise the moment the
/// sweep reaches it, and a syllable held longer than this stretches its rise to match.
const RISE_LEAST: f32 = 1.1;
/// A syllable held this long, in seconds, starts to glow, and one held `GLOW_LONG` glows fully.
/// The strength grows evenly in between.
const GLOW_SHORT: f32 = 0.6;
const GLOW_LONG: f32 = 1.2;
/// How strong the glow of a syllable held `GLOW_LONG` is.
const GLOW: f32 = 0.25;
/// How soft that glow is, relative to the verse size.
const GLOW_BLUR: f32 = 0.14;
/// The softest the glow gets however small the verse is, so the side panel's smaller text still
/// shows a halo past the edges of its letters.
const GLOW_BLUR_LEAST: Pixels = px(4.);
/// A syllable held this long, in seconds, brightens over the first half of its hold up to
/// `GLOW_MOST`.
const GLOW_LONGEST: f32 = 2.2;
const GLOW_MOST: f32 = 0.35;
/// How see-through a glowing letter turns at `GLOW_MOST`, so its glow shows through it the way
/// it does in Apple Music while its outline stays sharp.
const GLOW_SEE: f32 = 0.12;
/// The finest step, in pixels, the font size of a swollen letter or of a verse growing into the
/// lead moves by. Each step is drawn as text of its own, so a coarser step keeps fewer glyphs in
/// the atlas.
const SIZE_STEP: f32 = 0.125;
/// How long, in seconds, a glow takes to fade out once its syllable ends. A short syllable takes
/// at most a third of its length.
const GLOW_FADE: f32 = 0.4;
/// A syllable held this long, in seconds, starts to swell, and one held `SWELL_LONG` swells
/// fully. Shorter syllables keep their size.
const SWELL_SHORT: f32 = 1.5;
const SWELL_LONG: f32 = 2.5;
/// How much larger a fully swollen letter grows.
const SWELL: f32 = 0.1;
/// How far, relative to the verse size, a swollen word inside its row may reach past either of
/// its ends, so a long word grows less and never closes the space to its neighbours.
const SWELL_ROOM: f32 = 0.1;
/// How far below the middle of its line a letter's baseline sits, relative to the verse size. A
/// swollen letter grows up from its baseline.
const BASELINE: f32 = 0.35;
/// How long, in seconds, a swollen letter takes to settle back once its syllable ends.
const SWELL_SETTLE: f32 = 0.7;
/// How much of its syllable a swollen letter takes to grow.
const SWELL_GROW: f32 = 0.5;
/// How far into its syllable the last letter starts to grow, after the first. The letters'
/// growth overlaps so much that neighbours only ever differ a little in size.
const SWELL_SPREAD: f32 = 0.35;
/// How long, in seconds, the last letter of a swollen syllable waits after the first before it
/// settles back.
const SWELL_WAVE: f32 = 0.15;
/// How much faster than its song's usual pace the karaoke fill may run. A word timed faster
/// than this, often by a slip in the timings, is spread into the words after it instead of
/// flashing past.
const PACE_HEADROOM: f32 = 2.;
/// The pace limit never drops below this many letters a second, so a slow ballad still fills a
/// quick word at a natural speed.
const PACE_LEAST: f32 = 10.;
/// The furthest the fill may fall behind the singing while it keeps to the pace limit. A word
/// that would need more runs faster instead.
const PACE_LAG: std::time::Duration = std::time::Duration::from_millis(400);
/// How far past the ends of a karaoke row its outer slices reach, relative to the verse size, so
/// a glyph hanging over the start or end of the row is never clipped.
const SLICE_BLEED: f32 = 0.5;
// what a lane row actually takes, plus the gaps between lanes
const LANE_GAP_REM: f32 = 0.25;
const LANE_SLACK: f32 = 0.25;

/// Rows that `lyrics_wrap_rows` already broke, one line each. They never wrap again, because at
/// some window sizes gpui finds a row that measured as fitting a hair too wide and would push its
/// last word onto a line of its own.
pub(super) fn fixed_lyrics_lane(rows: &[SharedString], voice: Voice, sung: &Sung) -> Div {
    div()
        .flex()
        .flex_col()
        .children(rows.iter().map(move |row| {
            raised(
                div()
                    .relative()
                    .w_full()
                    .whitespace_nowrap()
                    .when(hugs_end(voice, sung.mirrored), |this| this.text_right())
                    .child(row.clone()),
                sung.rise,
                sung.off_grid,
            )
        }))
}

/// One verse drawn the way the sheet draws it at rest, with its karaoke sweep at `position` and
/// its romanized lane, but without the sheet's pointer handling, drift or growth animations.
pub(crate) fn verse(
    line: &music::LyricsLine,
    look: VerseLook,
    position: std::time::Duration,
    theme: &ui::Theme,
) -> Div {
    let karaoke = look.karaoke && effects();
    let ended = line_has_passed(line, position);
    let worded = karaoke && line.worded() && line.words.is_some();
    let tint = match (look.active, ended) {
        (true, _) if worded => quiet(theme),
        (true, _) => theme.foreground,
        (false, true) => quiet(theme).opacity(PAST),
        (false, false) => quiet(theme).opacity(AHEAD),
    };
    let mirrored = right_to_left(&line.text);
    let sung = Sung {
        karaoke,
        lane: look.lane,
        scripts: look.scripts,
        theme: *theme,
        karaoke_tint: karaoke_tint(line, look.active, position, theme),
        rise: px(0.),
        swell: false,
        off_grid: false,
        fit: 1.,
        size: look.size,
        rise_steps: 1.,
        glow: false,
        pace: f32::INFINITY,
        mirrored,
    };
    let primary = match (
        worded && primary_karaoke_visible(line, look.active, position),
        line.words.as_deref(),
    ) {
        (true, Some(words)) => karaoke_lane(
            &loose_plan(&line.text, words),
            line.start,
            words,
            position,
            look.size,
            line.voice,
            &sung,
        ),
        _ => div()
            .w_full()
            .when(hugs_end(line.voice, mirrored), |this| this.text_right())
            .child(SharedString::from(line.text.clone())),
    };
    let active_size = active_verse_size(look.size);
    let haze = match effects() {
        true => look.haze,
        false => 0.,
    };

    div()
        .w_full()
        .px(look.size * VERSE_SIDE_PADDING)
        .py(look.size * VERSE_PADDING)
        .text_size(match look.active {
            true => active_size,
            false => look.size,
        })
        .line_height(active_size * ui::LEADING)
        .text_color(tint)
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .when(hugs_end(line.voice, mirrored), |this| {
                    this.items_end().text_right()
                })
                .child(primary)
                .when_some(
                    selected_romanization(&line.romanized, look.scripts),
                    |this, text| this.child(romanized_lyrics_lane(text, look.lane, theme)),
                ),
        )
        .when(haze > 0., |this| this.opacity(1. - VEIL * haze))
        .map(|this| match look.size * BLUR * haze {
            soft if soft > HAZE_LEAST => this.blur(soft),
            _ => this,
        })
}

/// The verse and lane sizes the sheet sets at `scale`, in the side panel or in Now playing,
/// leaving out how much a large window grows Now playing's.
pub(crate) fn verse_sizes(panel: bool, scale: f32, theme: &ui::Theme) -> (Pixels, Pixels) {
    let verse = match panel {
        true => theme.text(Text::Large),
        false => theme.text(Text::Title) + FULLSCREEN_VERSE_GROWTH,
    };
    (verse * scale, theme.text(Text::Body) * scale)
}

/// The gap between lyric phrases, scaled with the text in both the sheet and its preview.
pub(crate) fn verse_gap(verse: Pixels) -> Pixels {
    verse * VERSE_GAP
}

// a lane with no measured plan of its own, split on the spot
fn loose_plan(line: &str, words: &[music::LyricsWord]) -> Wrapped {
    let parts = karaoke_parts(line, words);
    let fragments = parts
        .iter()
        .map(|(text, _)| SharedString::from(text.clone()))
        .collect::<Vec<_>>();
    let spoken = parts.iter().map(|(_, word)| *word).collect::<Vec<_>>();
    Wrapped {
        rtl: right_to_left(line),
        spans: Vec::new(),
        fragments,
        spoken,
        rows: Vec::new(),
        widths: Vec::new(),
        text: Vec::new(),
        cells: Vec::new(),
        letters: Vec::new(),
    }
}

pub(super) fn karaoke_lane(
    plan: &Wrapped,
    line_start: std::time::Duration,
    words: &[music::LyricsWord],
    position: std::time::Duration,
    verse: Pixels,
    voice: Voice,
    sung: &Sung,
) -> Div {
    let edge_fade = verse * REVEAL;
    let Wrapped {
        fragments, spoken, ..
    } = plan;
    let windows = (0..words.len())
        .map(|word| karaoke_window(line_start, words, word))
        .collect::<Vec<_>>();
    let windows = paced(windows, words, sung.pace);
    let sweep = |word: usize| match windows.get(word) {
        Some(&(start, end)) => progress_between(start, end, position),
        None => 0.,
    };
    // the letters move by spoken unit, which splits a long syllable written without spaces
    let (units, moments) = spoken_units(plan, &windows);
    let unit_of = |fragment: usize| units.get(fragment).copied().unwrap_or(fragment);
    // a word on screen is sung from the start of its first unit to the end of its last, and is
    // held as long as its longest unit
    let span_of = |first: usize, last: usize| {
        let (start, end) = (moments.get(first)?.0, moments.get(last)?.1);
        let held = moments
            .get(first..=last)?
            .iter()
            .map(|&(start, end)| end.saturating_sub(start))
            .max()
            .unwrap_or_default();
        Some((start, end, held))
    };
    let rise_of = |first: usize, last: usize| match span_of(first, last) {
        Some((start, end, _)) => rising(start, end, position),
        None => 0.,
    };
    let glow_of = |first: usize, last: usize| match span_of(first, last) {
        Some((start, end, held)) if sung.glow => glowing(start, end, held, position),
        _ => 0.,
    };
    let swells_of = |first: usize, last: usize| {
        span_of(first, last).is_some_and(|(_, _, held)| held.as_secs_f32() > SWELL_SHORT)
    };
    let swell_of =
        |first: usize, last: usize, letter: usize, letters: usize| match span_of(first, last) {
            Some((start, end, held)) if sung.swell => {
                swelling(start, end, held, position, letter, letters)
            }
            _ => 0.,
        };
    // a right-to-left line is read from its right edge, so its fill grows from there, and the
    // text inside it hangs from that edge to line up with the text beneath
    let rtl = plan.rtl;
    let overlay = |text: SharedString, reveal: Reveal, tint: gpui::Hsla| {
        div()
            .absolute()
            .map(|this| match rtl {
                true => this.right_0(),
                false => this.left_0(),
            })
            .top_0()
            .bottom_0()
            .map(|this| match reveal.width {
                Some(width) => this.w(width),
                None => this.w(relative(reveal.share)),
            })
            .overflow_hidden()
            .text_color(tint)
            .when(reveal.soft > px(0.), |this| match rtl {
                true => this.fade_sides(reveal.soft, px(0.)),
                false => this.fade_sides(px(0.), reveal.soft),
            })
            .child(
                div()
                    .whitespace_nowrap()
                    .when(rtl, |this| this.absolute().top_0().right_0())
                    .child(text),
            )
    };
    let lit = |text: SharedString, reveal: Reveal| {
        div()
            .relative()
            .flex_none()
            .whitespace_nowrap()
            .child(text.clone())
            .when(reveal.shown, |this| {
                this.child(overlay(text, reveal, sung.karaoke_tint))
            })
    };

    match plan.rows.is_empty() {
        false => div()
            .flex()
            .flex_col()
            .text_left()
            .children((0..plan.rows.len()).map(|row| {
                let reveal = revealed(plan, row, &windows, position, edge_fade, sung.fit);
                let paint = || lit(plan.text[row].clone(), reveal);
                div()
                    .flex()
                    .when(hugs_end(voice, sung.mirrored), |this| this.justify_end())
                    .child(risen_row(
                        plan,
                        row,
                        reveal,
                        &paint,
                        Letters {
                            rise: &rise_of,
                            glow: &glow_of,
                            swell: &swell_of,
                            swells: &swells_of,
                            unit: &unit_of,
                        },
                        verse,
                        sung,
                    ))
            })),
        true => div()
            .flex()
            .flex_wrap()
            // right-to-left words flow from the right, where row-reverse starts, so for them
            // the far end of a row is its left
            .when(rtl, |this| this.flex_row_reverse())
            .text_left()
            .when(hugs_end(voice, sung.mirrored) != rtl, |this| {
                this.justify_end()
            })
            .children((0..fragments.len()).map(|index| {
                let share = sweep(spoken.get(index).copied().unwrap_or(index));
                let reveal = Reveal {
                    shown: share > 0.,
                    width: None,
                    share,
                    soft: match share < 1. {
                        true => edge_fade * ((1. - share) / LANDING).min(1.),
                        false => px(0.),
                    },
                };
                let unit = unit_of(index);
                let share = rise_of(unit, unit);
                raised(
                    lit(fragments[index].clone(), reveal),
                    sung.rise * share,
                    sung.off_grid,
                )
            })),
    }
}

/// How the letters of a karaoke row move at the current position, asked per word on screen by
/// its first and last spoken syllable, so a word made of several syllables rises, glows and
/// swells once over the whole time it is sung.
struct Letters<'a> {
    /// How far a word has risen, from 0 on the line to 1.
    rise: &'a dyn Fn(usize, usize) -> f32,
    /// The opacity of a word's glow, 0 where it does not glow.
    glow: &'a dyn Fn(usize, usize) -> f32,
    /// How much larger the `letter`th of a word's `letters` is drawn than its own size, 0 where
    /// it is not swollen.
    swell: &'a dyn Fn(usize, usize, usize, usize) -> f32,
    /// Whether a word is held long enough to swell at all.
    swells: &'a dyn Fn(usize, usize) -> bool,
    /// The spoken unit a fragment of the row belongs to, which every other question is asked by.
    unit: &'a dyn Fn(usize) -> usize,
}

/// One letter of a karaoke row and how it stands at the current position.
#[derive(Clone, Copy)]
struct Mark {
    /// Which word on screen it belongs to, counted along the row.
    word: usize,
    /// Where the letter starts along the row.
    start: Pixels,
    /// Where the next letter starts, or the row ends.
    end: Pixels,
    /// The point of its word on screen it swells away from: the word's start when the word ends
    /// the row, so it grows into the free room after it, and the word's middle otherwise.
    anchor: Pixels,
    /// How far it has risen, from 0 to 1.
    share: f32,
    /// The opacity of its word's glow.
    glow: f32,
    /// How much larger it is drawn than its own size.
    grown: f32,
    /// Whether its word swells, which keeps its row drawn letter by letter the whole time its
    /// verse is sung, so the row never changes how it is drawn in the middle of a syllable.
    big: bool,
}

/// One measured row of a karaoke verse whose words rise one after another as the sweep reaches
/// them, with a faint glow over a long held syllable whose letters also swell a little.
/// Every letter is its own whole glyph at the place the row's shaping gave it, so a letter moves
/// without cutting into its neighbours, and the sweep is laid over each letter from the same
/// front so its soft edge runs across them unbroken. A row whose letters all stand together is
/// drawn whole by `paint`.
fn risen_row(
    plan: &Wrapped,
    row: usize,
    reveal: Reveal,
    paint: &dyn Fn() -> Div,
    letters: Letters,
    verse: Pixels,
    sung: &Sung,
) -> Div {
    // the cells were measured at the active size, and a verse drawn smaller scales them down
    let cells = plan.cells.get(row).map(Vec::as_slice).unwrap_or_default();
    let texts = plan.letters.get(row).map(Vec::as_slice).unwrap_or_default();
    let word_of = |fragment: usize| (letters.unit)(fragment);
    let row_width = plan.rows[row]
        .clone()
        .map(|index| plan.widths.get(index).copied().unwrap_or(px(0.)))
        .fold(px(0.), |sum, width| sum + width)
        * sung.fit;
    let moving = sung.rise > px(0.);
    // each spoken syllable of the row with its first cell and how many cells it has
    let mut syllables: Vec<(usize, usize, usize)> = Vec::new();
    let mut first = 0;
    while first < cells.len() {
        let word = word_of(cells[first].1);
        let count = cells[first..]
            .iter()
            .take_while(|&&(_, fragment)| word_of(fragment) == word)
            .count();
        syllables.push((word, first, count));
        first += count;
    }
    // syllables written together, like "On" and "ly", make one word on screen, which rises and
    // swells as one so it never breaks into a staircase
    let mut marks: Vec<Mark> = Vec::with_capacity(cells.len());
    let mut at = 0;
    while at < syllables.len() {
        let joined = syllables[at + 1..]
            .iter()
            .zip(&syllables[at..])
            .take_while(|&(&(_, next, _), &(_, _, _))| {
                let left = plan
                    .fragments
                    .get(cells[next - 1].1)
                    .map_or("", |text| text.as_ref());
                let right = plan
                    .fragments
                    .get(cells[next].1)
                    .map_or("", |text| text.as_ref());
                !separable(left, right)
            })
            .count();
        let group = &syllables[at..=at + joined];
        let (first_word, first_cell, _) = group[0];
        let (last_word, last_cell, last_count) = group[group.len() - 1];
        let cells_end = last_cell + last_count;
        let count = cells_end - first_cell;
        let from = cells[first_cell].0 * sung.fit;
        let end = cells
            .get(cells_end)
            .map_or(row_width, |next| next.0 * sung.fit);
        let anchor = match cells_end >= cells.len() {
            true => from,
            false => (from + end) / 2.,
        };
        let share = match moving {
            true => {
                ((letters.rise)(first_word, last_word) * sung.rise_steps).round() / sung.rise_steps
            }
            false => 0.,
        };
        let big = sung.swell && (letters.swells)(first_word, last_word);
        let glow = (letters.glow)(first_word, last_word);
        // a word that ends its row grows into the free room after it, and any other one only as
        // far as leaves the spaces around it open
        let room = match cells_end >= cells.len() {
            true => 1.,
            false => (SWELL_ROOM * 2. * sung.size.as_f32() / (end - from).as_f32().max(1.) / SWELL)
                .min(1.),
        };
        for cell in first_cell..cells_end {
            let letter = cell - first_cell;
            marks.push(Mark {
                word: at,
                start: cells[cell].0 * sung.fit,
                end: cells
                    .get(cell + 1)
                    .map_or(row_width, |next| next.0 * sung.fit),
                anchor,
                share,
                glow,
                grown: match big {
                    true => room * (letters.swell)(first_word, last_word, letter, count),
                    false => 0.,
                },
                big,
            });
        }
        at += group.len();
    }
    let together = marks.first().is_none_or(|first| {
        marks
            .iter()
            .all(|mark| mark.share == first.share && mark.glow <= 0. && !mark.big)
    });
    if together {
        let share = marks.first().map_or(0., |mark| mark.share);
        return raised(paint(), sung.rise * share, sung.off_grid);
    }

    let rtl = plan.rtl;
    let bleed = verse * SLICE_BLEED;
    let place = move |this: Div, near: Pixels| match rtl {
        true => this.right(near),
        false => this.left(near),
    };
    let tint = sung.karaoke_tint;
    let front = reveal.width.unwrap_or(row_width * reveal.share);
    // the fill as the words are timed, before `revealed` stretched it to carry the soft edge past
    // the row's ends, so a syllable's first letter starts to glow just as the syllable starts
    let timed = match reveal.width.is_some() && row_width > px(0.) {
        true => front * (row_width / (row_width + reveal.soft)),
        false => front,
    };
    let blur = (verse * GLOW_BLUR).max(GLOW_BLUR_LEAST);
    // a right-to-left word is drawn whole, since its letters join across its syllables and
    // shaping them one by one would break them apart
    let mut pieces: Vec<(Mark, SharedString)> = Vec::with_capacity(marks.len());
    for (mark, text) in marks.iter().zip(texts) {
        match pieces.last_mut() {
            Some((last, joined)) if rtl && last.word == mark.word => {
                last.end = mark.end;
                // a joined word swells only as far as all of its letters do
                last.grown = last.grown.min(mark.grown);
                *joined = SharedString::from(format!("{joined}{text}"));
            }
            _ => pieces.push((*mark, text.clone())),
        }
    }
    let glyphs = pieces.iter().map(|(mark, text)| {
        // a swollen letter is drawn at the size it has grown to rather than scaled as a layer,
        // which would soften it, and its box is the letter's own box at that size
        let drawn = match mark.grown > 0. {
            true => {
                (sung.size.as_f32() * (1. + mark.grown) / SIZE_STEP).round() * SIZE_STEP
                    / sung.size.as_f32()
            }
            false => 1.,
        };
        let width = mark.end - mark.start;
        // how far past the letter's start the sweep has reached
        let reached = front - mark.start;
        // a letter glows as far as the fill has crossed it, so the glow follows the fill
        let glow = match reveal.shown && width > px(0.) {
            true => mark.glow * ease_in_out(((timed - mark.start) / width).clamp(0., 1.)),
            false => 0.,
        };
        // a glowing letter lets some of its glow through
        let lit = tint.opacity(1. - GLOW_SEE * (glow / GLOW_MOST).min(1.));
        // the letter moves away from its anchor by its exact growth rather than by the stepped
        // size it is drawn at, since one size step moves a letter far from its anchor by a
        // whole pixel or more, and the box reaches `bleed` past the letter on every side, so
        // nothing it paints is cut
        let near = mark.anchor + (mark.start - mark.anchor) * (1. + mark.grown) - bleed * drawn;
        let span = (width + bleed * 2.) * drawn;
        // A letter that never moves, in a verse kept on the grid, stays hinted on a whole-pixel
        // baseline as the whole row draws it, so it never shifts when a neighbour starts to glow.
        // Every box inside keeps its fraction across, since a rounded one would shift the letter.
        let rest = !sung.off_grid && mark.share <= 0. && drawn == 1.;
        let grid = move |this: Div| match rest {
            true => this.pixel_snap(true).pixel_snap_x(false),
            false => this,
        };
        let glyph = || {
            grid(place(div().absolute().top(bleed), bleed * drawn))
                .whitespace_nowrap()
                .child(text.clone())
        };
        let full = reveal.shown && reached - reveal.soft >= width + bleed;
        let partly = reveal.shown && !full && reached > -bleed;
        let halo = (glow > 0.).then(|| {
            glyph()
                .text_color(gpui::transparent_black())
                .text_shadow([TextShadow {
                    color: tint.opacity(glow),
                    offset: Point::default(),
                    blur: blur * drawn,
                }])
        });
        let sweep = partly.then(|| {
            let soft = reveal.soft * drawn;
            grid(place(div().absolute().top_0().bottom_0(), px(0.)))
                .w((reached + bleed) * drawn)
                .overflow_hidden()
                .text_color(lit)
                .map(|this| match rtl {
                    true => this.fade_sides(soft, px(0.)),
                    false => this.fade_sides(px(0.), soft),
                })
                .child(glyph())
        });
        let letter = grid(place(div().absolute().top(-bleed).bottom(-bleed), near))
            .w(span)
            .when(drawn != 1., |this| this.text_size(sung.size * drawn))
            .children(halo)
            .child(glyph())
            // a sung letter lies over its unsung self, as the sweep does while it crosses it, so
            // it keeps its colour when the sweep moves on
            .when(full, |this| this.child(glyph().text_color(lit)))
            .children(sweep);
        // a larger letter sits centred on its line, so it rises by what that moves its baseline
        // and grows up from where it stands
        let lift = sung.rise * mark.share + sung.size * BASELINE * (drawn - 1.);
        risen(letter, lift, bleed)
    });

    // the letters keep the unrounded places the shaping gave them, so a letter stands where the
    // whole row draws it however the row lands on the pixel grid
    div()
        .relative()
        .flex_none()
        .pixel_snap(false)
        .child(paint().invisible())
        .children(glyphs)
}

/// Raises a positioned element by `rise` through layout. Its parent opts out of pixel snapping,
/// so the rise keeps its fraction and its text is drawn at a quarter pixel rather than stepping
/// a whole one or softening in a layer. `above` is how far the element already reaches above its
/// place.
fn risen(word: Div, rise: Pixels, above: Pixels) -> Div {
    match rise > px(0.) {
        true => word.top(-above - rise),
        false => word,
    }
}

/// Raises an element in the flow by `rise`, in a wrapper that keeps its place on the pixel grid
/// and lets the element inside move between pixels. An element at rest stays on the grid unless
/// `off_grid` asks it to be drawn the way it is when it moves.
fn raised(word: Div, rise: Pixels, off_grid: bool) -> Div {
    match rise > px(0.) || off_grid {
        true => div().pixel_snap(false).child(risen(word, rise, px(0.))),
        false => word,
    }
}

/// How far a fully risen letter of a `verse` sized line stands above it, in whole device pixels
/// at `scale` so a risen letter sits on the pixel grid.
pub(super) fn letter_rise(verse: Pixels, scale: f32) -> Pixels {
    px((verse.as_f32() * LETTER_RISE * scale).round().max(1.) / scale)
}

/// How far a syllable sung from `start` to `end` has risen at `position`, from 0 to 1. Its letters
/// rise together, so a word never breaks into a staircase, in a slow rise that starts when the
/// sweep reaches it and keeps going while the sweep crosses the rest of the line. A syllable held
/// longer than `RISE_LEAST` stretches the rise to its own length. The result depends only on the
/// position, so a seek lands every word where it belongs.
/// The spoken units a line moves by, one for every fragment of `plan`, and when each unit is
/// sung. A word written without spaces and timed as one syllable, like a line of Japanese sung
/// as a single word, is sung a character at a time, so each of its fragments becomes a unit of
/// its own over an even share of the word's time. Any other word is one unit.
fn spoken_units(
    plan: &Wrapped,
    windows: &[(std::time::Duration, std::time::Duration)],
) -> (Vec<usize>, Vec<(std::time::Duration, std::time::Duration)>) {
    let mut units = Vec::with_capacity(plan.spoken.len());
    let mut moments = Vec::new();
    let mut index = 0;
    while index < plan.spoken.len() {
        let word = plan.spoken[index];
        let count = plan.spoken[index..]
            .iter()
            .take_while(|&&other| other == word)
            .count();
        let (start, end) = windows.get(word).copied().unwrap_or_default();
        let unspaced = count > 1
            && plan.fragments[index..index + count].iter().all(|fragment| {
                fragment
                    .chars()
                    .all(|letter| wide(letter) || letter.is_whitespace())
            });
        match unspaced {
            true => {
                let span = end.saturating_sub(start);
                for part in 0..count {
                    units.push(moments.len());
                    moments.push((
                        start + span.mul_f32(part as f32 / count as f32),
                        start + span.mul_f32((part + 1) as f32 / count as f32),
                    ));
                }
            }
            false => {
                units.extend(std::iter::repeat_n(moments.len(), count));
                moments.push((start, end));
            }
        }
        index += count;
    }
    (units, moments)
}

fn rising(
    start: std::time::Duration,
    end: std::time::Duration,
    position: std::time::Duration,
) -> f32 {
    let held = end.saturating_sub(start);
    let span = held.max(std::time::Duration::from_secs_f32(RISE_LEAST));
    let progress = progress_between(start, start + span, position);
    1. - (1. - progress) * (1. - progress)
}

/// The opacity of the glow over a word sung from `start` to `end`, at `position`, whose longest
/// syllable is `held`. Only a word with a syllable held past `GLOW_SHORT` glows, from the moment
/// it starts. The glow holds through the word, keeps brightening through its first half when the
/// hold passes `GLOW_LONG`, and fades out once the word ends. Each letter shows only as much of it
/// as the fill has reached, so the glow spreads across the word with the fill.
fn glowing(
    start: std::time::Duration,
    end: std::time::Duration,
    held: std::time::Duration,
    position: std::time::Duration,
) -> f32 {
    let secs = held.as_secs_f32();
    let weight = ((secs - GLOW_SHORT) / (GLOW_LONG - GLOW_SHORT)).clamp(0., 1.);
    if weight <= 0. || position < start {
        return 0.;
    }
    let sung = end.saturating_sub(start);
    let fade = sung
        .div_f32(3.)
        .min(std::time::Duration::from_secs_f32(GLOW_FADE));
    let gone = ease_in_out(progress_between(end, end + fade, position));
    let longer = ease_in_out(((secs - GLOW_LONG) / (GLOW_LONGEST - GLOW_LONG)).clamp(0., 1.));
    let swell = ease_in_out(progress_between(start, start + sung / 2, position));
    (GLOW * weight + (GLOW_MOST - GLOW) * longer * swell) * (1. - gone)
}

/// How much larger the `letter`th of the `letters` of a word sung from `start` to `end`, whose
/// longest syllable is `held`, is drawn at `position`, 0 at its own size. Only a word with a
/// syllable held past `SWELL_SHORT` swells. The letters start to grow one after another over the
/// first part of the word and are full grown well before it ends, then settle back one after
/// another once it has.
fn swelling(
    start: std::time::Duration,
    end: std::time::Duration,
    held: std::time::Duration,
    position: std::time::Duration,
    letter: usize,
    letters: usize,
) -> f32 {
    let secs = held.as_secs_f32();
    let weight = ease_in_out(((secs - SWELL_SHORT) / (SWELL_LONG - SWELL_SHORT)).clamp(0., 1.));
    if weight <= 0. {
        return 0.;
    }
    let sung = end.saturating_sub(start);
    let along = letter as f32 / letters.max(1) as f32;
    let from = start + sung.mul_f32(SWELL_SPREAD * along);
    let grow = ease_in_out(progress_between(
        from,
        from + sung.mul_f32(SWELL_GROW),
        position,
    ));
    let settle_from = end + std::time::Duration::from_secs_f32(SWELL_WAVE * along);
    let settle = ease_in_out(progress_between(
        settle_from,
        settle_from + std::time::Duration::from_secs_f32(SWELL_SETTLE),
        position,
    ));
    SWELL * weight * grow * (1. - settle)
}

#[derive(Clone, Copy)]
struct Reveal {
    shown: bool,
    width: Option<Pixels>,
    share: f32,
    /// How wide the soft edge at the far end of the fill is.
    soft: Pixels,
}

/// How far the karaoke fill has reached across one row at `position`. The fill follows one
/// smooth curve through the start and end of every word in the row, so its speed changes
/// gradually from word to word and eases in and out around rests rather than surging at the
/// start of each word. `fit` scales the measured row to the size the verse is drawn at.
fn revealed(
    plan: &Wrapped,
    row: usize,
    windows: &[(std::time::Duration, std::time::Duration)],
    position: std::time::Duration,
    fade: Pixels,
    fit: f32,
) -> Reveal {
    // the time and place every word of the row starts and ends at
    let mut keys: Vec<(f32, f32)> = Vec::new();
    let mut key = |at: f32, reach: Pixels| match keys.last_mut() {
        Some(last) if at <= last.0 => last.1 = last.1.max(reach.as_f32()),
        _ => keys.push((
            at,
            keys.last().map_or(0., |last| last.1).max(reach.as_f32()),
        )),
    };
    let mut offset = px(0.);
    let mut fragments = plan.rows[row].clone().peekable();
    while let Some(first) = fragments.next() {
        let word = plan.spoken.get(first).copied().unwrap_or(first);
        let from = offset;
        let mut last = first;
        offset += plan.widths.get(first).copied().unwrap_or(px(0.));
        while let Some(next) = fragments.next_if(|&next| plan.spoken.get(next) == Some(&word)) {
            offset += plan.widths.get(next).copied().unwrap_or(px(0.));
            last = next;
        }
        let Some(&(start, end)) = windows.get(word) else {
            continue;
        };
        // a word that wraps onto the next row spends only its share of its time on this one
        let (before, whole) = plan.spans.get(first).copied().unwrap_or((px(0.), px(0.)));
        let after = plan
            .spans
            .get(last)
            .map_or(whole, |&(before, _)| before + plan.widths[last]);
        let (enter, leave) = match whole > px(0.) {
            true => (before / whole, after / whole),
            false => (0., 1.),
        };
        let span = (end - start.min(end)).as_secs_f32();
        key(start.as_secs_f32() + span * enter, from);
        key(start.as_secs_f32() + span * leave, offset);
    }
    // the rows were measured at the active size, and a verse drawn smaller scales them down
    let front = px(monotone(&keys, position.as_secs_f32())) * fit;
    let offset = offset * fit;

    // The soft edge keeps one width the whole way across the row, centred on the front. The
    // front is stretched so the edge starts wholly before the first letter and ends wholly
    // past the last, which leaves an untouched row dark and a finished one fully lit.
    let reach = match offset > px(0.) {
        true => front * ((offset + fade) / offset),
        false => px(0.),
    };

    Reveal {
        shown: reach > px(0.),
        width: Some(reach),
        share: 1.,
        soft: fade,
    }
}

/// The value at `at` of a monotone cubic through `keys`, which are (time, value) pairs with both
/// rising. It never overshoots a key, eases in from the first and out to the last, and holds
/// still along a stretch where the value does not change. Before the first key it is 0 and after
/// the last it is the last value.
fn monotone(keys: &[(f32, f32)], at: f32) -> f32 {
    let (Some(&(first, _)), Some(&(end, last))) = (keys.first(), keys.last()) else {
        return 0.;
    };
    if at <= first {
        return 0.;
    }
    if at >= end {
        return last;
    }
    let segment = keys.windows(2).position(|pair| at < pair[1].0).unwrap_or(0);
    let slope = |index: usize| {
        let (t0, x0) = keys[index];
        let (t1, x1) = keys[index + 1];
        (x1 - x0) / (t1 - t0).max(f32::EPSILON)
    };
    let span = |index: usize| keys[index + 1].0 - keys[index].0;
    // the tangent at a key, the weighted harmonic mean of the slopes on either side, as PCHIP
    // takes it, and flat at both ends and wherever the value stops changing
    let tangent = |index: usize| {
        if index == 0 || index + 1 >= keys.len() {
            return 0.;
        }
        let (before, after) = (slope(index - 1), slope(index));
        if before <= 0. || after <= 0. {
            return 0.;
        }
        let (left, right) = (span(index - 1), span(index));
        let (w1, w2) = (2. * right + left, right + 2. * left);
        (w1 + w2) / (w1 / before + w2 / after)
    };
    let (t0, x0) = keys[segment];
    let (_, x1) = keys[segment + 1];
    let h = span(segment).max(f32::EPSILON);
    let s = ((at - t0) / h).clamp(0., 1.);
    let (s2, s3) = (s * s, s * s * s);
    (2. * s3 - 3. * s2 + 1.) * x0
        + (s3 - 2. * s2 + s) * h * tangent(segment)
        + (-2. * s3 + 3. * s2) * x1
        + (s3 - s2) * h * tangent(segment + 1)
}

pub(super) fn secondary_lyrics_lane(
    lane: &music::LyricsLane,
    plan: Option<&Wrapped>,
    line_passed: bool,
    position: std::time::Duration,
    dimming: Option<u64>,
    voice: Voice,
    sung: &Sung,
) -> gpui::AnyElement {
    let theme = &sung.theme;
    let passed = line_passed || lane.sung_end().is_some_and(|end| position >= end);
    let shade = |singing: bool| {
        let active =
            singing && position >= lane.start && lane.sung_end().is_none_or(|end| position < end);
        // a sung lane keeps the colour its fill runs over from the moment its line is sung, so
        // it does not jump when its own singing starts
        let karaoke = singing && sung.karaoke && lane.worded();

        match (active, passed, karaoke) {
            (_, _, true) => quiet(theme),
            (true, _, false) => theme.foreground,
            (false, true, false) => quiet(theme).opacity(PAST),
            (false, false, false) => quiet(theme).opacity(AHEAD),
        }
    };
    // a lane only shows under the line being sung
    let tint = shade(true);
    let size = sung.lane;
    let karaoke_capable = sung.karaoke && lane.worded();
    // a lane holds still while the line above it grows and rises
    let still = Sung {
        glow: false,
        fit: 1.,
        size,
        rise: px(0.),
        swell: false,
        off_grid: false,
        ..*sung
    };
    let lyrics =
        div()
            .text_size(size)
            .map(|this| match (karaoke_capable, lane.words.as_ref(), plan) {
                (true, Some(words), Some(plan)) => this.child(karaoke_lane(
                    plan, lane.start, words, position, size, voice, &still,
                )),
                (true, Some(words), None) => this.child(karaoke_lane(
                    &loose_plan(&lane.text, words),
                    lane.start,
                    words,
                    position,
                    size,
                    voice,
                    &still,
                )),
                (_, _, Some(plan)) => this.child(fixed_lyrics_lane(&plan.text, voice, &still)),
                _ => this.child(SharedString::from(lane.text.clone())),
            });
    let held = shade(true);
    let lyrics = match dimming {
        Some(departure) => lyrics
            .motion(("lane-dim", departure as usize), Motion::Quick, {
                move |this, t| this.text_color(mix(held, tint, t))
            })
            .into_any_element(),
        None => lyrics.text_color(tint).into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .when(hugs_end(voice, sung.mirrored), |this| {
            this.items_end().text_right()
        })
        .child(lyrics)
        .when_some(
            selected_romanization(&lane.romanized, sung.scripts),
            |this, text| this.child(romanized_lyrics_lane(text, size, theme)),
        )
        .into_any_element()
}

pub(super) fn secondary_lane_started(
    lane: &music::LyricsLane,
    position: std::time::Duration,
) -> bool {
    position >= lane.start
}

pub(super) fn selected_romanization(
    romanized: &Option<music::RomanizedText>,
    scripts: Option<RomanizationScripts>,
) -> Option<String> {
    let romanized = romanized.as_ref()?;
    scripts?
        .contains(romanized.writing_system)
        .then(|| romanized.text.clone())
}

/// Which source a sheet came from and who wrote the song when it names them. A source that asks to
/// be credited is named as that service, with its link.
pub(super) fn credit_lines(source: &str, writers: &[String]) -> CreditLines {
    let credit = lyrics::credit(source);
    let from = match (source == lyrics::LOCAL, credit) {
        (true, _) => t!("lyrics-source-local"),
        (false, Some(credit)) => t!("lyrics-source", source = credit.name),
        (false, None) => t!("lyrics-source", source = source),
    };
    let by = (!writers.is_empty()).then(|| {
        let writers = writers.join(", ");
        t!("lyrics-writers", writers = writers.as_str())
    });
    let link = credit.map(|credit| credit.url);
    CreditLines { from, link, by }
}

/// A fingerprint of a font name, so the sheet notices a change of font without keeping a copy.
pub(super) fn font_key(font: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    font.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn romanized_lyrics_lane(text: String, size: Pixels, theme: &ui::Theme) -> Div {
    div()
        .text_size(size)
        .text_color(quiet(theme))
        .child(SharedString::from(text))
}

fn karaoke_window(
    line_start: std::time::Duration,
    words: &[music::LyricsWord],
    index: usize,
) -> (std::time::Duration, std::time::Duration) {
    let word = &words[index];
    let start = match index {
        0 => line_start.min(word.start),
        _ => word.start,
    };
    let sung = word.end.max(start);
    let end = match words.get(index + 1) {
        // a rest after a word ends its sweep there rather than dragging it along
        Some(next) => match sung > start {
            true => next.start.max(start).min(sung),
            false => next.start.max(start),
        },
        None => sung,
    };
    (start, end)
}

/// How many letters of a word the fill runs through, leaving out the spaces around it.
fn letters_in(word: &music::LyricsWord) -> usize {
    word.text.trim().chars().count().max(1)
}

/// The fastest the karaoke fill may run through `lines`, in letters a second: `PACE_HEADROOM`
/// times the pace of the song's median word, and never below `PACE_LEAST`. Lyrics without word
/// timings set no limit.
pub(super) fn pace_limit(lines: &[music::LyricsLine]) -> f32 {
    let mut paces = lines
        .iter()
        .filter_map(|line| Some((line.start, line.words.as_deref()?)))
        .flat_map(|(start, words)| {
            (0..words.len()).map(move |index| {
                let (from, to) = karaoke_window(start, words, index);
                letters_in(&words[index]) as f32 / (to - from).as_secs_f32().max(0.01)
            })
        })
        .collect::<Vec<_>>();
    if paces.is_empty() {
        return f32::INFINITY;
    }
    let middle = paces.len() / 2;
    let (_, median, _) = paces.select_nth_unstable_by(middle, f32::total_cmp);
    (*median * PACE_HEADROOM).max(PACE_LEAST)
}

/// The fill windows of a line's words, retimed so the fill never runs faster than `pace` letters
/// a second. A word too quick for it ends later, pushing the words after it along until a rest
/// lets the fill catch up, and the fill never falls more than `PACE_LAG` behind the singing.
fn paced(
    windows: Vec<(std::time::Duration, std::time::Duration)>,
    words: &[music::LyricsWord],
    pace: f32,
) -> Vec<(std::time::Duration, std::time::Duration)> {
    if !pace.is_finite() {
        return windows;
    }
    let mut free = std::time::Duration::ZERO;
    windows
        .into_iter()
        .zip(words)
        .map(|((start, end), word)| {
            let begin = start.max(free).min(start + PACE_LAG);
            let least = std::time::Duration::from_secs_f32(letters_in(word) as f32 / pace);
            let finish = (begin + least).min(end + PACE_LAG).max(end).max(begin);
            free = finish;
            (begin, finish)
        })
        .collect()
}

#[cfg(test)]
fn karaoke_fragments(line: &str, words: &[music::LyricsWord]) -> Vec<String> {
    karaoke_parts(line, words)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

fn karaoke_parts(line: &str, words: &[music::LyricsWord]) -> Vec<(String, usize)> {
    let mut starts = Vec::with_capacity(words.len());
    let mut cursor = 0;
    for word in words {
        if word.text.is_empty() {
            return spaced_words(words);
        }
        let Some(remainder) = line.get(cursor..) else {
            return spaced_words(words);
        };
        let Some(relative) = remainder.find(&word.text) else {
            return spaced_words(words);
        };
        let start = cursor + relative;
        starts.push(start);
        cursor = start + word.text.len();
    }

    starts
        .iter()
        .enumerate()
        .flat_map(|(index, start)| {
            let start = match index {
                0 => 0,
                _ => *start,
            };
            let end = starts.get(index + 1).copied().unwrap_or(line.len());
            plain_lyrics_fragments(&line[start..end])
                .into_iter()
                .map(move |piece| (piece, index))
        })
        .collect()
}

fn spaced_words(words: &[music::LyricsWord]) -> Vec<(String, usize)> {
    words
        .iter()
        .enumerate()
        .flat_map(|(index, word)| {
            let mut text = word.text.clone();
            if words
                .get(index + 1)
                .is_some_and(|next| needs_space(&word.text, &next.text))
            {
                text.push(' ');
            }
            plain_lyrics_fragments(&text)
                .into_iter()
                .map(move |piece| (piece, index))
        })
        .collect()
}

fn needs_space(left: &str, right: &str) -> bool {
    let Some(last) = left.chars().next_back() else {
        return false;
    };
    let Some(first) = right.chars().next() else {
        return false;
    };
    if last.is_whitespace() || first.is_whitespace() {
        return false;
    }
    if wide(last) || wide(first) {
        return false;
    }
    !matches!(last, '(' | '[' | '{' | '\'' | '’' | '-' | '—')
        && !matches!(
            first,
            ')' | ']' | '}' | ',' | '.' | '!' | '?' | ';' | ':' | '%' | '\'' | '’' | '-' | '—'
        )
}

/// How far along a transition started at this moment is, asking for frames while
/// it runs.
pub(super) fn ramp(at: std::time::Instant, window: &mut Window) -> f32 {
    let span = Motion::Base.span().as_secs_f32().max(f32::EPSILON);
    let progress = (at.elapsed().as_secs_f32() / span).clamp(0., 1.);
    if progress < 1. {
        window.request_animation_frame();
    }
    ease_out_expo(progress)
}

/// Rounds a font size, or the part of one a verse has grown by, to the nearest `SIZE_STEP`, so
/// text that grows or shrinks through many sizes keeps few of them in the glyph atlas.
pub(super) fn stepped_size(size: Pixels) -> Pixels {
    px((size.as_f32() / SIZE_STEP).round() * SIZE_STEP)
}

/// How much a window grows fullscreen lyrics past `LYRICS_FRAME`. The tighter of its width and
/// height decides, and a window no larger than the frame, stacked layouts included, keeps 1.
pub(super) fn lyrics_frame_scale(viewport: Size<Pixels>) -> f32 {
    (viewport.width / LYRICS_FRAME.width)
        .min(viewport.height / LYRICS_FRAME.height)
        .clamp(1., LYRICS_FRAME_MOST)
}

pub(super) fn active_verse_size(verse: Pixels) -> Pixels {
    verse + ACTIVE_VERSE_GROWTH
}

pub(super) fn lyrics_parts(
    line: &str,
    words: Option<&[music::LyricsWord]>,
) -> Vec<(String, usize)> {
    match words {
        Some(words) if !words.is_empty() => karaoke_parts(line, words),
        _ => plain_lyrics_fragments(line)
            .into_iter()
            .enumerate()
            .map(|(index, piece)| (piece, index))
            .collect(),
    }
}

fn plain_lyrics_fragments(line: &str) -> Vec<String> {
    let mut fragments = Vec::new();
    let mut start = 0;
    let mut spacing = false;
    let mut before = None;
    let mut previous = None;
    for (index, letter) in line.char_indices() {
        if letter.is_whitespace() {
            spacing = true;
        } else if spacing
            || previous.is_some_and(|previous| {
                parts(previous, letter) || hyphen_break(before, previous, letter)
            })
        {
            fragments.push(line[start..index].to_owned());
            start = index;
            spacing = false;
        }
        before = previous;
        previous = Some(letter);
    }
    if start < line.len() {
        fragments.push(line[start..].to_owned());
    }
    fragments
}

// everything a line needs to lay out and light up, measured once per width
#[derive(Clone)]
pub(super) struct Wrapped {
    pub(super) fragments: Vec<SharedString>,
    pub(super) spoken: Vec<usize>,
    pub(super) rows: Vec<Range<usize>>,
    pub(super) widths: Vec<Pixels>,
    pub(super) spans: Vec<(Pixels, Pixels)>,
    pub(super) text: Vec<SharedString>,
    /// Whether the line reads right to left, which sets the side its karaoke fill starts from.
    pub(super) rtl: bool,
    /// Where each row may be cut for its letters to rise on their own, as the offset of every
    /// letter from the row's reading start and the fragment it belongs to. A right-to-left row
    /// is cut only between fragments, since its letters are not measured one by one.
    pub(super) cells: Vec<Vec<(Pixels, usize)>>,
    /// The text of every cell in `cells`, a letter with its combining marks or, in a
    /// right-to-left row, a whole fragment.
    pub(super) letters: Vec<Vec<SharedString>>,
}

pub(super) fn lyrics_wrap_rows(
    parts: &[(String, usize)],
    font_size: Pixels,
    width: Pixels,
    window: &mut Window,
) -> Option<Wrapped> {
    if width <= px(0.) {
        return None;
    }

    let mut style = window.text_style();
    style.font_weight = FontWeight::SEMIBOLD;
    let fragments = parts
        .iter()
        .map(|(text, _)| SharedString::from(text.clone()))
        .collect::<Vec<_>>();
    let spoken = parts.iter().map(|(_, word)| *word).collect::<Vec<_>>();
    // one shaped line per verse rather than one per fragment: a line of wide
    // characters is a shaping call each otherwise, and the widths that come back
    // this way also carry the kerning across a boundary
    let whole = SharedString::from(
        parts
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<String>(),
    );
    let rtl = right_to_left(&whole);
    let (widths, marks) = match has_right_to_left(&whole) {
        // right-to-left text sits left of what follows it, so positions along the shaped line no
        // longer measure a fragment: each is shaped on its own instead, and cut only at its ends
        true => parts
            .iter()
            .map(|(text, _)| {
                let run = style.to_run(text.len());
                let width = window
                    .text_system()
                    .shape_line(SharedString::from(text.clone()), font_size, &[run], None)
                    .width;
                (width, vec![px(0.)])
            })
            .unzip::<_, _, Vec<_>, Vec<_>>(),
        false => {
            let run = style.to_run(whole.len());
            let shaped = window
                .text_system()
                .shape_line(whole, font_size, &[run], None);
            let mut widths = Vec::with_capacity(parts.len());
            let mut marks = Vec::with_capacity(parts.len());
            let mut at = 0;
            let mut left = shaped.x_for_index(0);
            for (text, _) in parts {
                marks.push(
                    text.char_indices()
                        .map(|(char_at, _)| shaped.x_for_index(at + char_at) - left)
                        .collect::<Vec<_>>(),
                );
                at += text.len();
                let right = shaped.x_for_index(at);
                widths.push(right - left);
                left = right;
            }
            (widths, marks)
        }
    };
    let breaks = fragments
        .iter()
        .enumerate()
        .map(|(index, fragment)| match index.checked_sub(1) {
            Some(previous) => {
                separable(&fragments[previous], fragment)
                    || hyphen_joins(&fragments[previous], fragment)
            }
            None => true,
        })
        .collect::<Vec<_>>();
    let rows = wrap_fragment_widths(&widths, &breaks, width);
    let text = rows
        .iter()
        .map(|row| {
            SharedString::from(parts[row.clone()].iter().fold(
                String::new(),
                |mut whole, (piece, _)| {
                    whole.push_str(piece);
                    whole
                },
            ))
        })
        .collect::<Vec<_>>();
    let (cells, letters) = rows
        .iter()
        .map(|row| {
            let mut cells: Vec<(Pixels, usize)> = Vec::new();
            let mut letters: Vec<String> = Vec::new();
            let mut offset = px(0.);
            for index in row.clone() {
                let text = parts[index].0.as_str();
                // a fragment measured one letter at a time is cut at every letter, and one
                // measured whole stays one piece
                let starts = match marks[index].len() == text.chars().count() {
                    true => text.char_indices().map(|(at, _)| at).collect::<Vec<_>>(),
                    false => vec![0],
                };
                for (piece, mark) in marks[index].iter().enumerate() {
                    let at = offset + *mark;
                    let bytes = starts.get(piece).copied().unwrap_or(text.len())
                        ..starts.get(piece + 1).copied().unwrap_or(text.len());
                    let letter = text.get(bytes).unwrap_or_default();
                    // a combining mark has no width of its own and stays with its letter
                    match (cells.last(), letters.last_mut()) {
                        (Some(&(last, _)), Some(previous)) if at <= last => {
                            previous.push_str(letter)
                        }
                        _ => {
                            cells.push((at, index));
                            letters.push(letter.to_owned());
                        }
                    }
                }
                offset += widths[index];
            }
            let letters = letters
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>();
            (cells, letters)
        })
        .unzip::<_, _, Vec<_>, Vec<_>>();

    Some(Wrapped {
        rtl,
        cells,
        letters,
        spans: word_spans(&spoken, &widths),
        fragments,
        spoken,
        rows,
        widths,
        text,
    })
}

// a fragment's own slice of the word it belongs to
fn word_spans(spoken: &[usize], widths: &[Pixels]) -> Vec<(Pixels, Pixels)> {
    let words = spoken.iter().copied().max().map_or(0, |last| last + 1);
    let mut wholes = vec![px(0.); words];
    for (index, word) in spoken.iter().enumerate() {
        wholes[*word] += widths.get(index).copied().unwrap_or(px(0.));
    }
    let mut befores = vec![px(0.); words];
    spoken
        .iter()
        .enumerate()
        .map(|(index, word)| {
            let before = befores[*word];
            befores[*word] += widths.get(index).copied().unwrap_or(px(0.));
            (before, wholes[*word])
        })
        .collect()
}

fn separable(left: &str, right: &str) -> bool {
    // spacing ends a row
    if right.starts_with(char::is_whitespace) {
        return false;
    }
    if left.ends_with(char::is_whitespace) {
        return true;
    }

    match (left.chars().next_back(), right.chars().next()) {
        (Some(left), Some(right)) => parts(left, right),
        _ => false,
    }
}

/// Whether a row may end between two fragments because `left` ends in a hyphen joining it to
/// `right`. Letter rise keeps such syllables together, so only wrapping asks this.
fn hyphen_joins(left: &str, right: &str) -> bool {
    let mut ending = left.chars().rev();
    match (ending.next(), right.chars().next()) {
        (Some(hyphen), Some(after)) => hyphen_break(ending.next(), hyphen, after),
        _ => false,
    }
}

/// Whether a row may end after `hyphen` when it joins two words, as in `La-la-la` or
/// `twenty-one`. A leading dash or one before a digit stays with what follows.
fn hyphen_break(before: Option<char>, hyphen: char, after: char) -> bool {
    matches!(hyphen, '-' | '\u{2010}')
        && before.is_some_and(char::is_alphanumeric)
        && after.is_alphabetic()
}

fn wide(letter: char) -> bool {
    matches!(letter,
        '\u{2E80}'..='\u{303E}'
        | '\u{3041}'..='\u{33FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{A000}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7AF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FF60}'
    )
}

fn parts(left: char, right: char) -> bool {
    if !wide(left) || !wide(right) {
        return false;
    }

    !matches!(
        right,
        '、' | '。'
            | '，'
            | '．'
            | '！'
            | '？'
            | '：'
            | '；'
            | '」'
            | '』'
            | '）'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '・'
            | 'ー'
            | '…'
            | '々'
            | 'ゝ'
            | 'ゞ'
            | 'っ'
            | 'ッ'
    ) && !matches!(left, '「' | '『' | '（' | '【' | '〈' | '《' | '〔')
}

fn wrap_fragment_widths(widths: &[Pixels], breaks: &[bool], width: Pixels) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut used = px(0.);

    for (index, fragment) in widths.iter().copied().enumerate() {
        if index > start
            && used + fragment > width
            && let Some(split) = (start + 1..=index)
                .rev()
                .find(|at| breaks.get(*at).copied().unwrap_or(true))
        {
            rows.push(start..split);
            used = widths[split..index].iter().copied().sum();
            start = split;
        }
        used += fragment;
    }
    if start < widths.len() {
        rows.push(start..widths.len());
    }
    rows
}

pub(super) fn anchored_lyrics_offset(
    view: Pixels,
    item: Pixels,
    height: Pixels,
    reach: Pixels,
) -> Pixels {
    let delta = view - item + height * PIN;
    delta.clamp(-reach, px(0.))
}

pub(super) fn progress_between(
    start: std::time::Duration,
    end: std::time::Duration,
    position: std::time::Duration,
) -> f32 {
    if position < start {
        return 0.;
    }
    if position >= end {
        return 1.;
    }
    let span = (end - start).as_secs_f32();
    ((position - start).as_secs_f32() / span).clamp(0., 1.)
}

pub(super) fn instrumental_gap_before(
    lines: &[music::LyricsLine],
    index: usize,
) -> std::time::Duration {
    let start = lines[index].start;
    match index {
        0 => start,
        _ => {
            let previous = &lines[index - 1];
            start.saturating_sub(previous.sung_end().unwrap_or(previous.start))
        }
    }
}

pub(super) fn active_instrumental(
    lines: &[music::LyricsLine],
    position: std::time::Duration,
) -> Option<usize> {
    let next_line = lines.iter().position(|line| line.start > position)?;
    let gap = instrumental_gap_before(lines, next_line);
    let start = lines[next_line].start.saturating_sub(gap);
    (gap >= INSTRUMENTAL_BREAK && position >= start).then_some(next_line)
}

pub(super) fn lyric_row_count(lines: &[music::LyricsLine]) -> usize {
    lines.len()
        + (0..lines.len())
            .filter(|index| instrumental_gap_before(lines, *index) >= INSTRUMENTAL_BREAK)
            .count()
}

fn line_row(lines: &[music::LyricsLine], index: usize) -> usize {
    index
        + (0..=index)
            .filter(|line| instrumental_gap_before(lines, *line) >= INSTRUMENTAL_BREAK)
            .count()
}

pub(super) fn active_lyrics_row(
    lines: &[music::LyricsLine],
    position: std::time::Duration,
) -> Option<usize> {
    if let Some(index) = sung_line(lines, position) {
        return Some(line_row(lines, index));
    }
    let index = active_instrumental(lines, position)?;
    line_row(lines, index).checked_sub(1)
}

pub(super) fn sung_line(
    lines: &[music::LyricsLine],
    position: std::time::Duration,
) -> Option<usize> {
    match active_instrumental(lines, position) {
        Some(_) => None,
        None => lyrics::active(lines, position),
    }
}

pub(super) fn lanes_room(
    lanes: &[music::LyricsLane],
    scripts: Option<RomanizationScripts>,
    size: Pixels,
    leading: Pixels,
    width: Pixels,
    window: &mut Window,
) -> Pixels {
    let rows = lanes
        .iter()
        .map(|lane| {
            let spoken = wrapped_rows(&lane.text, size, width, window);
            let romanized = selected_romanization(&lane.romanized, scripts)
                .map_or(0, |text| wrapped_rows(&text, size, width, window));
            spoken + romanized
        })
        .sum::<usize>();

    // a lane inherits the line height of the verse, not its own text size
    let gaps = window.rem_size() * LANE_GAP_REM * lanes.len().saturating_sub(1) as f32;

    leading * (rows as f32 + LANE_SLACK) + gaps
}

fn wrapped_rows(text: &str, size: Pixels, width: Pixels, window: &mut Window) -> usize {
    let parts = lyrics_parts(text, None);
    lyrics_wrap_rows(&parts, size, width, window).map_or(1, |wrapped| wrapped.rows.len().max(1))
}

/// Draws a sheet row `shift` away from where layout put it. A moved row goes in a wrapper, so the
/// sheet's scroll handle keeps measuring where the row rests, which the haze and the follow read.
/// A row at rest goes in bare, since it lays out the same, unless `margined` says it carries an
/// outer margin the wrapper's bounds have to keep.
pub(super) fn adrift(
    row: impl Styled + IntoElement,
    shift: Pixels,
    margined: bool,
    window: &Window,
) -> gpui::AnyElement {
    if shift == px(0.) && !margined {
        return row.into_any_element();
    }
    let grid = snapped(shift, window);

    div()
        .w_full()
        .flex()
        .flex_col()
        .items_start()
        .child(
            row.top(grid)
                .layer_translate(gpui::point(px(0.), shift - grid)),
        )
        .into_any_element()
}

/// The bounds the sheet's scroll handle holds for its rows, which read as none at all while they
/// still describe the sheet shown before this one.
#[derive(Clone, Copy)]
pub(super) struct LaidRows<'a> {
    scroll: &'a ScrollHandle,
    stale: bool,
}

impl<'a> LaidRows<'a> {
    pub(super) fn new(scroll: &'a ScrollHandle, stale: bool) -> Self {
        Self { scroll, stale }
    }

    /// Where layout put `row` last frame, or `None` before this sheet's rows have been laid out.
    pub(super) fn row(&self, row: usize) -> Option<Bounds<Pixels>> {
        match self.stale {
            true => None,
            false => self.scroll.bounds_for_item(row),
        }
    }
}

pub(super) struct Place {
    pub(super) top: Pixels,
    pub(super) height: Pixels,
    pub(super) travel: f32,
    pub(super) along: f32,
}

// shift is drawn, not laid out
pub(super) fn viewport_place(
    rows: LaidRows,
    row: usize,
    view: Bounds<Pixels>,
    shift: Pixels,
) -> Option<Place> {
    let height = view.size.height;
    let item = rows.row(row)?;
    if height <= px(0.) {
        return None;
    }
    let top = item.origin.y - view.origin.y + rows.scroll.offset().y + shift;
    let travel = top - height * PIN;
    let reach = height
        * match travel >= px(0.) {
            true => 1. - PIN,
            false => PIN,
        };
    Some(Place {
        top,
        height: item.size.height,
        travel: (travel / reach.max(px(1.))).clamp(-1., 1.),
        along: (top / height).clamp(0., 1.),
    })
}

pub(super) fn viewport_haze(
    rows: LaidRows,
    row: usize,
    view: Bounds<Pixels>,
    margin: Pixels,
    drift: Pixels,
) -> f32 {
    // A row not laid out yet is hazed in full, so it comes in hazed rather than sharp for a
    // frame before its haze lands.
    let Some(place) = viewport_place(rows, row, view, drift) else {
        return 1.;
    };
    // `view` may stop above a translucent bar, and the rows under it still show through
    if place.top + place.height + margin < px(0.)
        || place.top - margin > rows.scroll.bounds().size.height
    {
        return 0.;
    }
    place.travel.abs().powf(HAZE)
}

#[derive(Clone, Copy, Default)]
pub(super) struct Drag {
    pub(super) step: Pixels,
    pub(super) beat: f32,
    pub(super) downward: bool,
    pub(super) most: Pixels,
}

pub(super) fn lag_spring(along: f32) -> SpringConfig {
    let frequency = 1. - LAG_STAGGER * along.clamp(0., 1.);
    let spring = Springs::LYRICS_ROW;
    SpringConfig::new(
        spring.stiffness * frequency * frequency,
        spring.damping * frequency,
        spring.mass,
    )
}

// incoming rows last
pub(super) fn viewport_along(
    rows: LaidRows,
    row: usize,
    view: Bounds<Pixels>,
    downward: bool,
) -> f32 {
    let Some(place) = viewport_place(rows, row, view, px(0.)) else {
        return 0.;
    };
    match downward {
        true => place.along,
        false => 1. - place.along,
    }
}

/// A row's blur rounded to the nearest `HAZE_STEP`.
pub(super) fn stepped(blur: Pixels) -> Pixels {
    HAZE_STEP * (blur / HAZE_STEP).round()
}

pub(super) fn line_has_passed(line: &music::LyricsLine, position: std::time::Duration) -> bool {
    line.sung_end().is_some_and(|end| position >= end)
}

/// When a line's own words end, leaving out the backing vocals under it. A line that is no
/// longer the one being sung shows none of its lanes, so only its own words keep it lit.
pub(super) fn own_sung_end(line: &music::LyricsLine) -> Option<std::time::Duration> {
    line.words
        .as_ref()
        .and_then(|words| words.iter().rev().find(|word| !word.text.trim().is_empty()))
        .map(|word| word.end.max(word.start).max(line.start))
        .or(line.end)
}

/// How long a line keeps its karaoke after its own words end: a paced fill may finish up to
/// `PACE_LAG` late, and a swollen letter settles after that, before the line is drawn plain.
fn karaoke_tail() -> std::time::Duration {
    (PACE_LAG + std::time::Duration::from_secs_f32(SWELL_SETTLE + SWELL_WAVE))
        .max(Motion::Control.span())
}

pub(super) fn primary_karaoke_visible(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
) -> bool {
    line_active
        || (position >= line.start
            && own_sung_end(line).is_some_and(|end| position < end + karaoke_tail()))
}

fn primary_karaoke_fade(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
) -> f32 {
    if line_active {
        return 0.;
    }
    own_sung_end(line).map_or(0., |end| {
        progress_between(end, end + Motion::Control.span(), position)
    })
}

/// The colour of a line's sung letters at `position`. They lie over the line's own letters, so
/// a lit layer in the line's translucent colour would double it, and it fades out instead.
pub(super) fn karaoke_tint(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
    theme: &ui::Theme,
) -> gpui::Hsla {
    theme
        .foreground
        .opacity(1. - primary_karaoke_fade(line, line_active, position))
}

pub(super) fn background_line_singing(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
) -> bool {
    !line_active && position >= line.start && own_sung_end(line).is_some_and(|end| position < end)
}

pub(super) fn instrumental_row(progress: f32, past: bool, verse: Pixels, theme: &ui::Theme) -> Div {
    let note_size = verse * 1.;
    div()
        .flex()
        .items_center()
        .gap_2()
        .py(verse * 0.45)
        .children((0..3).map(|index| {
            let note_progress = (progress * 3. - index as f32).clamp(0., 1.);
            let tint = match past {
                true => quiet(theme).opacity(PAST),
                false => mix(quiet(theme).opacity(AHEAD), theme.primary, note_progress),
            };
            div()
                .size(note_size)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(icons::path("icons/music-2.svg"))
                        .size(note_size)
                        .text_color(tint),
                )
        }))
}

pub(super) fn wordless(key: &'static str, icon: &'static str) -> gpui::AnyElement {
    Vacancy::new(i18n::lookup(key, None))
        .spoken(key)
        .icon(icon)
        .flex_1()
        .into_any_element()
}

/// Whether a line by `voice` sits against the right edge. The lead voice starts on the side its
/// script starts from, and a counter voice answers from the other.
pub(super) fn hugs_end(voice: Voice, mirrored: bool) -> bool {
    voice.lead() == mirrored
}

/// Whether most lines of `lyrics` read right to left, as Arabic or Hebrew do, so the lyrics sit
/// against the right edge. Lines without a letter that has a direction do not count.
pub(super) fn reads_right_to_left(lyrics: &music::Lyrics) -> bool {
    let lean = |text: &str| match unicode_bidi::get_base_direction(text) {
        Direction::Rtl => 1,
        Direction::Ltr => -1,
        Direction::Mixed => 0,
    };
    let leaning: i32 = match lyrics {
        music::Lyrics::Plain { text, .. } => text.lines().map(lean).sum(),
        music::Lyrics::Synced { lines } => lines.iter().map(|line| lean(&line.text)).sum(),
    };
    leaning > 0
}

/// Whether `text` starts right to left, going by its first letter that has a direction.
fn right_to_left(text: &str) -> bool {
    unicode_bidi::get_base_direction(text) == Direction::Rtl
}

/// Whether any letter of `text` reads right to left.
pub(super) fn has_right_to_left(text: &str) -> bool {
    text.chars().any(|letter| {
        matches!(
            unicode_bidi::bidi_class(letter),
            BidiClass::R | BidiClass::AL
        )
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{LyricsLine, LyricsWord};
    use state::{QueuePosition, QueueSections as Sections, QueueSlot as Slot};
    use ui::Springs;

    use super::{
        active_lyrics_row, anchored_lyrics_offset, background_line_singing, karaoke_fragments,
        karaoke_tail, karaoke_window, lag_spring, line_has_passed, line_row, lyric_row_count,
        plain_lyrics_fragments, primary_karaoke_fade, primary_karaoke_visible,
        wrap_fragment_widths,
    };
    use gpui::px;
    use ui::Motion;

    fn slots(sections: Sections) -> Vec<Slot> {
        (0..sections.len())
            .filter_map(|i| sections.slot(i))
            .collect()
    }

    #[test]
    fn lays_out_every_section() {
        let sections = Sections::new(
            2,
            true,
            [
                state::QueueKind::Context,
                state::QueueKind::Queued,
                state::QueueKind::Context,
                state::QueueKind::Suggested,
            ],
        );

        assert_eq!(sections.current_index(), Some(4));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-history"),
                Slot::Track(QueuePosition::Past(0)),
                Slot::Track(QueuePosition::Past(1)),
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(0)),
                Slot::Header("queue-next-in-queue"),
                Slot::Track(QueuePosition::Upcoming(1)),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(2)),
                Slot::Header("queue-similar"),
                Slot::Track(QueuePosition::Upcoming(3)),
            ]
        );
    }

    #[test]
    fn suggests_similar_tracks_without_anything_up_next() {
        let sections = Sections::new(0, true, [state::QueueKind::Suggested]);

        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-similar"),
                Slot::Track(QueuePosition::Upcoming(0)),
            ]
        );
    }

    #[test]
    fn drops_headers_for_empty_sections() {
        let sections = Sections::new(0, true, [state::QueueKind::Context]);

        assert_eq!(sections.current_index(), Some(1));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(0)),
            ]
        );
    }

    #[test]
    fn lays_out_history_without_a_current_track() {
        let sections = Sections::new(1, false, []);

        assert_eq!(sections.current_index(), None);
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-history"),
                Slot::Track(QueuePosition::Past(0))
            ]
        );
    }

    #[test]
    fn an_empty_queue_has_no_rows() {
        let sections = Sections::new(0, false, []);

        assert_eq!(sections.len(), 0);
        assert_eq!(sections.current_index(), None);
    }

    #[test]
    fn a_long_instrumental_pause_gets_its_own_lyrics_row() {
        let lines = [
            LyricsLine {
                start: Duration::from_secs(2),
                end: Some(Duration::from_secs(5)),
                text: "first".to_owned(),
                ..Default::default()
            },
            LyricsLine {
                start: Duration::from_secs(12),
                end: Some(Duration::from_secs(15)),
                text: "second".to_owned(),
                ..Default::default()
            },
        ];

        assert_eq!(lyric_row_count(&lines), 3);
        assert_eq!(line_row(&lines, 0), 0);
        assert_eq!(line_row(&lines, 1), 2);
        assert_eq!(active_lyrics_row(&lines, Duration::from_secs(8)), Some(1));
        assert_eq!(active_lyrics_row(&lines, Duration::from_secs(13)), Some(2));
    }

    #[test]
    fn word_timing_exposes_a_pause_hidden_by_the_line_end() {
        let lines = [
            LyricsLine {
                start: Duration::from_secs(2),
                end: Some(Duration::from_secs(12)),
                text: "first".to_owned(),
                words: Some(vec![LyricsWord {
                    start: Duration::from_secs(2),
                    end: Duration::from_secs(5),
                    text: "first".to_owned(),
                }]),
                ..Default::default()
            },
            LyricsLine {
                start: Duration::from_secs(12),
                end: Some(Duration::from_secs(15)),
                text: "second".to_owned(),
                ..Default::default()
            },
        ];

        assert_eq!(lyric_row_count(&lines), 3);
        assert_eq!(active_lyrics_row(&lines, Duration::from_secs(8)), Some(1));
        assert!(line_has_passed(&lines[0], Duration::from_secs(8)));
    }

    #[test]
    fn lyrics_follow_uses_unscrolled_item_bounds() {
        let offset = anchored_lyrics_offset(px(0.), px(200.), px(100.), px(500.));

        assert_eq!(offset, px(-170.));
    }

    #[test]
    fn lyrics_follow_preserves_a_subpixel_target() {
        let offset = anchored_lyrics_offset(px(0.25), px(200.125), px(100.5), px(500.));

        assert!((offset.as_f32() - -169.725).abs() < 0.001);
    }

    #[test]
    fn karaoke_uses_spacing_from_the_complete_line() {
        let text = "I said oooh I'm drowning in the night";
        let words = ["I", "said", "oooh", "I'm", "drowning", "in", "the", "night"]
            .into_iter()
            .enumerate()
            .map(|(index, text)| LyricsWord {
                start: Duration::from_millis(index as u64 * 100),
                end: Duration::from_millis(index as u64 * 100 + 100),
                text: text.to_owned(),
            })
            .collect::<Vec<_>>();

        let fragments = karaoke_fragments(text, &words);

        assert_eq!(fragments.concat(), text);
        assert_eq!(
            fragments,
            [
                "I ",
                "said ",
                "oooh ",
                "I'm ",
                "drowning ",
                "in ",
                "the ",
                "night"
            ]
        );
    }

    #[test]
    fn plain_lyrics_keep_spacing_in_breakable_fragments() {
        let fragments = plain_lyrics_fragments("Ладони полны слёзок, но время");

        assert_eq!(fragments.concat(), "Ладони полны слёзок, но время");
        assert_eq!(fragments, ["Ладони ", "полны ", "слёзок, ", "но ", "время"]);
    }

    #[test]
    fn lyrics_wrap_at_the_active_size_plan() {
        let rows = wrap_fragment_widths(&[px(40.), px(35.), px(30.), px(20.)], &[true; 4], px(80.));

        assert_eq!(rows, [0..2, 2..4]);
    }

    #[test]
    fn lyrics_keep_an_oversized_fragment_on_its_own_row() {
        let rows = wrap_fragment_widths(&[px(120.), px(30.), px(30.)], &[true; 3], px(80.));

        assert_eq!(rows, [0..1, 1..3]);
    }

    #[test]
    fn lyrics_row_springs_stagger_without_changing_their_damping_ratio() {
        let (first_frequency, first_ratio) = lag_spring(0.).canonical();
        let (last_frequency, last_ratio) = lag_spring(1.).canonical();

        assert!(first_frequency > last_frequency);
        assert!((first_ratio - last_ratio).abs() < f32::EPSILON);
        assert!(
            first_ratio < 1.,
            "the lyrics settle should have a subtle overshoot"
        );
    }

    #[test]
    fn lyrics_keep_their_tuned_spring_presets() {
        assert_eq!(Springs::LYRICS_SCROLL.stiffness, 170.);
        assert_eq!(Springs::LYRICS_SCROLL.damping, 23.);
        assert_eq!(Springs::LYRICS_SCROLL.mass, 1.);
        assert_eq!(Springs::LYRICS_ROW.stiffness, 210.);
        assert_eq!(Springs::LYRICS_ROW.damping, 22.);
        assert_eq!(Springs::LYRICS_ROW.mass, 1.);
    }

    #[test]
    fn a_late_first_word_uses_the_whole_lead_in() {
        let words = vec![
            LyricsWord {
                start: Duration::from_millis(1500),
                end: Duration::from_millis(1900),
                text: "first".to_owned(),
            },
            LyricsWord {
                start: Duration::from_millis(2000),
                end: Duration::from_millis(2400),
                text: "second".to_owned(),
            },
        ];

        assert_eq!(
            karaoke_window(Duration::from_millis(1000), &words, 0),
            (Duration::from_millis(1000), Duration::from_millis(1900))
        );
    }

    #[test]
    fn an_overlapped_primary_line_keeps_singing_in_the_background() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(8)),
            text: "Wake me up inside".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(8),
                text: "Wake me up inside".to_owned(),
            }]),
            ..Default::default()
        };

        assert!(!primary_karaoke_visible(
            &line,
            false,
            Duration::from_millis(1999)
        ));
        assert!(primary_karaoke_visible(
            &line,
            false,
            Duration::from_secs(5)
        ));
        assert!(primary_karaoke_visible(
            &line,
            false,
            Duration::from_secs(8)
        ));
        assert!(!primary_karaoke_visible(
            &line,
            false,
            Duration::from_secs(8) + karaoke_tail()
        ));
    }

    #[test]
    fn the_active_primary_line_keeps_its_completed_sweep_until_departure() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(5)),
            text: "line".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(5),
                text: "line".to_owned(),
            }]),
            ..Default::default()
        };

        assert!(primary_karaoke_visible(&line, true, Duration::from_secs(8)));
    }

    #[test]
    fn a_finished_background_line_fades_from_white_to_gray() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(8)),
            text: "Wake me up inside".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(8),
                text: "Wake me up inside".to_owned(),
            }]),
            ..Default::default()
        };
        let fade = Motion::Control.span();

        assert_eq!(
            primary_karaoke_fade(&line, false, Duration::from_millis(7999)),
            0.
        );
        assert_eq!(
            primary_karaoke_fade(&line, false, Duration::from_secs(8) + fade / 2),
            0.5
        );
        assert_eq!(
            primary_karaoke_fade(&line, false, Duration::from_secs(8) + fade),
            1.
        );
        assert_eq!(
            primary_karaoke_fade(&line, true, Duration::from_secs(8) + fade),
            0.
        );
    }

    #[test]
    fn only_a_currently_singing_background_line_gets_the_reduced_blur() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(8)),
            text: "Wake me up inside".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(8),
                text: "Wake me up inside".to_owned(),
            }]),
            ..Default::default()
        };

        assert!(!background_line_singing(
            &line,
            false,
            Duration::from_millis(1999)
        ));
        assert!(background_line_singing(
            &line,
            false,
            Duration::from_secs(5)
        ));
        assert!(!background_line_singing(
            &line,
            false,
            Duration::from_secs(8)
        ));
        assert!(!background_line_singing(
            &line,
            true,
            Duration::from_secs(5)
        ));
    }

    #[test]
    fn a_finished_line_stays_past_during_a_gap() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(5)),
            text: "line".to_owned(),
            ..Default::default()
        };

        assert!(line_has_passed(&line, Duration::from_secs(8)));
    }
}
