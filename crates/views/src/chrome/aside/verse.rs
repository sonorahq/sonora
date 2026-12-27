//! How the verses of a lyrics sheet are drawn: the karaoke fill, the glow and swell of sung
//! words, the lanes beside a verse and the timing that decides which line is sung.

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::prelude::*;

use gpui::accesskit::Role;
use gpui::{
    AnyElement, Bounds, Div, FontWeight, Pixels, ScrollHandle, SharedString, Size, SpringConfig,
    Stateful, Window, div, ease_in_out, point, px, relative, size,
};
use lyrics::romanize::{Reading, Stacked, Wording};
use music::{LyricsLane, LyricsLine, LyricsWord, RomanizedText, Voice};
use ui::{Emphasis, Emphasized as _, Motion, Springs, Text, Vacancy, ease_out_expo};
use unicode_bidi::{BidiClass, Direction};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::shared::{effects, quiet};

use super::lettering::{LetterLook, Lettering};
use super::sheet::{
    AHEAD, BLUR, INSTRUMENTAL_BREAK, PAST, PIN, Sung, VERSE_PADDING, VERSE_SIDE_PADDING, VerseLook,
};
use super::words::Words;

const HAZE: f32 = 0.45;
const VEIL: f32 = 0.3;
/// How many steps the veil of a row takes from clear to opaque: one per level of a colour
/// channel, finer than any colour can show. A row that glides keeps its colours from one frame to
/// the next until its veil has moved a whole step, so the renderer can reuse its blurred layer.
const VEIL_STEPS: f32 = 255.;
/// Below this a blur is not worth a layer of its own. The smallest `HAZE_STEP` falls under it,
/// since a quarter of a pixel cannot be seen and every distinct blur costs a whole layer.
pub(super) const HAZE_LEAST: Pixels = px(0.3);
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
pub(super) const GLOW_BLUR: f32 = 0.14;
/// The softest the glow gets however small the verse is, so the side panel's smaller text still
/// shows a halo past the edges of its letters.
pub(super) const GLOW_BLUR_LEAST: Pixels = px(4.);
/// A syllable held this long, in seconds, brightens over the first half of its hold up to
/// `GLOW_MOST`.
const GLOW_LONGEST: f32 = 2.2;
pub(super) const GLOW_MOST: f32 = 0.35;
/// How see-through a glowing letter turns at `GLOW_MOST`, so its glow shows through it the way
/// it does in Apple Music while its outline stays sharp.
pub(super) const GLOW_SEE: f32 = 0.12;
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
const PACE_LAG: Duration = Duration::from_millis(400);
/// How close to the end of the song a line may be closed to count as closed along with it, since
/// services round the length of a song to a second.
const CLOSED_WITH_SONG: Duration = Duration::from_secs(1);
/// How far past the ends of a karaoke row its outer slices reach, relative to the verse size, so
/// a glyph hanging over the start or end of the row is never clipped.
const SLICE_BLEED: f32 = 0.5;
// what a lane row actually takes, plus the gaps between lanes
pub(super) const LANE_GAP_REM: f32 = 0.25;
const LANE_SLACK: f32 = 0.25;
/// How much larger than the lane text unsynced lyrics are set, while staying below a synced verse.
const PLAIN_LYRICS_GROWTH: f32 = 1.15;

/// When something is sung, from its start to its end.
pub(super) type Span = (Duration, Duration);

/// Puts an element of the lyrics sheet out of focus.
pub(super) trait Haze: Styled + Sized {
    /// Veils the element `softness` of `VEIL` and blurs it by `blur` once that is worth a layer.
    fn haze(self, softness: f32, blur: Pixels) -> Self {
        let veiled = match softness > 0. {
            true => self.opacity(((1. - VEIL * softness) * VEIL_STEPS).round() / VEIL_STEPS),
            false => self,
        };
        match blur > HAZE_LEAST {
            true => veiled.blur(blur),
            false => veiled,
        }
    }
}

impl<E: Styled> Haze for E {}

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

/// One verse drawn the way the sheet draws it at rest, with its karaoke sweep at `position`,
/// the text under it and its translation, but without the sheet's pointer handling, drift or
/// growth animations.
pub(crate) fn verse(
    line: &LyricsLine,
    look: VerseLook,
    position: Duration,
    theme: &ui::Theme,
) -> Div {
    let Stacked { main, under } = look.reading.line(line);
    let karaoke = look.karaoke && effects();
    let ended = line_has_passed(line, position);
    let worded = karaoke && line.worded() && main.words.is_some();
    let tint = match (look.active, ended) {
        (true, _) if worded => quiet(theme),
        (true, _) => theme.foreground,
        (false, true) => quiet(theme).opacity(PAST),
        (false, false) => quiet(theme).opacity(AHEAD),
    };
    let mirrored = right_to_left(main.text);
    let sung = Sung {
        karaoke,
        lane: look.lane,
        reading: look.reading,
        theme: *theme,
        karaoke_tint: karaoke_tint(line, look.active, position, theme),
        rise: px(0.),
        swell: false,
        off_grid: false,
        fit: 1.,
        size: look.size,
        verse: look.size,
        rise_steps: 1.,
        glow: false,
        pace: f32::INFINITY,
        under_pace: f32::INFINITY,
        mirrored,
    };
    let singing = worded && primary_karaoke_visible(line, look.active, position);
    let primary = match (singing, main.words) {
        (true, Some(words)) => karaoke_lane(
            &loose_plan(main.text, words),
            line.start,
            words,
            position,
            line.voice,
            &sung,
            None,
        ),
        _ => div()
            .w_full()
            .when(hugs_end(line.voice, mirrored), |this| this.text_right())
            .child(SharedString::from(main.text.to_owned())),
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
        .emphasis(Emphasis::Lyric)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .when(hugs_end(line.voice, mirrored), |this| {
                    this.items_end().text_right()
                })
                .child(primary)
                .children(under.map(|under| {
                    under_lyrics_lane(
                        under,
                        None,
                        line.start,
                        singing.then_some(position),
                        line.voice,
                        &sung,
                    )
                }))
                .when_some(look.translation.clone(), |this, text| {
                    this.child(translation_lyrics_lane(text, None, look.lane, theme))
                }),
        )
        .haze(haze, look.size * BLUR * haze)
}

/// Unsynced lyrics as one paragraph, each line over its other text and its translation when it
/// has them, wrapped to `width` when they read right to left.
pub(super) fn plain_lyrics(
    text: &str,
    romanized: Option<&RomanizedText>,
    translated: Option<String>,
    width: Pixels,
    sung: &Sung,
    window: &mut Window,
) -> Stateful<Div> {
    let size = (sung.lane * PLAIN_LYRICS_GROWTH).round();
    let lines = sung.reading.plain(text, romanized).collect::<Vec<_>>();
    let translated_lines = translated
        .as_deref()
        .map_or_else(Vec::new, |text| text.lines().collect::<Vec<_>>());
    let stacked = lines.iter().any(|line| line.under.is_some()) || translated.is_some();
    let spoken = lines
        .iter()
        .map(|line| line.main.text)
        .collect::<Vec<_>>()
        .join("\n");
    // gpui wraps text by assuming each glyph sits right of the one before it, which right-to-left
    // text breaks, so such lyrics are wrapped here
    let rtl = has_right_to_left(text);
    let mut lane = |text: &str, size: Pixels, weight: FontWeight| match has_right_to_left(text) {
        true => {
            let parts = lyrics_parts(text, None);
            let rows = weighted_wrap_rows(&parts, size, weight, width, window)
                .filter(|plan| !plan.text.is_empty())
                .map_or_else(
                    || vec![SharedString::from(text.to_owned())],
                    |plan| plan.text,
                );
            fixed_lyrics_lane(&rows, Voice::Lead, sung)
        }
        false => div().child(SharedString::from(text.to_owned())),
    };
    div()
        .id("plain-lyrics")
        .role(Role::Paragraph)
        .aria_label(SharedString::from(spoken.clone()))
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(size)
        .emphasis(Emphasis::Lyric)
        .text_color(sung.theme.foreground)
        .when(sung.mirrored, |this| this.text_right())
        .map(|this| match rtl || stacked {
            false => this.child(SharedString::from(spoken)),
            true => this.children(lines.iter().enumerate().map(|(index, line)| {
                let translated = translated_lines.get(index).filter(|line| !line.is_empty());
                div()
                    .flex()
                    .flex_col()
                    .child(lane(line.main.text, size, Emphasis::Lyric.weight()))
                    .when_some(line.under, |this, under| {
                        this.child(
                            lane(under.text, sung.lane, Emphasis::Plain.weight())
                                .text_size(sung.lane)
                                .text_color(quiet(&sung.theme))
                                .emphasis(Emphasis::Plain),
                        )
                    })
                    .when_some(translated, |this, translated| {
                        this.child(
                            lane(translated, sung.lane, Emphasis::Plain.weight())
                                .text_size(sung.lane)
                                .text_color(quiet(&sung.theme))
                                .emphasis(Emphasis::Plain),
                        )
                    })
            })),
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
fn loose_plan(line: &str, words: &[LyricsWord]) -> Wrapped {
    Wrapped::unmeasured(&karaoke_parts(line, words), right_to_left(line))
}

pub(super) fn karaoke_lane(
    plan: &Wrapped,
    line_start: Duration,
    words: &[LyricsWord],
    position: Duration,
    voice: Voice,
    sung: &Sung,
    mut views: Option<&mut Words<'_>>,
) -> Div {
    let verse = sung.verse;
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
                // The row with its fill, or as it measures without the fill, which lies over it
                // and moves every frame of the sweep.
                let paint = |filled: bool| {
                    let reveal = Reveal {
                        shown: reveal.shown && filled,
                        ..reveal
                    };
                    lit(plan.text[row].clone(), reveal)
                };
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
                        sung,
                        views.as_deref_mut().map(|views| (views, line_start)),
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
    /// Whether its word is shaped and drawn as one piece, as right-to-left words are in any line,
    /// and so are words in cursive or top-bar scripts whose letters join across the word.
    whole: bool,
}

/// One measured row of a karaoke verse whose words rise, glow and swell as the sweep reaches
/// them, each letter a whole glyph at the place the row's shaping gave it so it moves without
/// cutting into its neighbours. A row whose letters all stand together is drawn whole by `paint`,
/// which draws it without its fill when given false, for the copy that only gives the row its size.
fn risen_row(
    plan: &Wrapped,
    row: usize,
    reveal: Reveal,
    paint: &dyn Fn(bool) -> Div,
    letters: Letters,
    sung: &Sung,
    views: Option<(&mut Words<'_>, Duration)>,
) -> Div {
    let verse = sung.verse;
    // the cells were measured at the active size, and a verse drawn smaller scales them down
    let cells = plan.cells.get(row).map(Vec::as_slice).unwrap_or_default();
    let texts = plan.letters.get(row).map(Vec::as_slice).unwrap_or_default();
    let word_of = |fragment: usize| (letters.unit)(fragment);
    let row_width = plan.rows[row]
        .clone()
        .map(|index| plan.widths.get(index).copied().unwrap_or(px(0.)))
        .fold(px(0.), |sum, width| sum + width)
        * sung.fit;
    let rtl = plan.rtl;
    let moving = sung.rise > px(0.);
    // each spoken syllable of the row with its first cell and how many cells it has
    let mut syllables: Vec<(usize, usize, usize)> = Vec::new();
    let mut first = 0;
    while first < cells.len() {
        let word = word_of(cells[first].1);
        let count = cells[first..]
            .iter()
            .take_while(|&&(_, fragment, _)| word_of(fragment) == word)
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
                    .get(cells[next - 1].2)
                    .map_or("", |text| text.as_ref());
                let right = plan
                    .fragments
                    .get(cells[next].1)
                    .map_or("", |text| text.as_ref());
                word_of(cells[next - 1].2) == word_of(cells[next].1) || !separable(left, right)
            })
            .count();
        let group = &syllables[at..=at + joined];
        let (first_word, first_cell, _) = group[0];
        let (_, last_cell, last_count) = group[group.len() - 1];
        let cells_end = last_cell + last_count;
        let last_word = word_of(cells[cells_end - 1].2);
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
        let whole = rtl
            || texts
                .get(first_cell..cells_end)
                .is_some_and(|word| word.iter().any(|text| joins_across_clusters(text)));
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
                whole,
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
        return raised(paint(true), sung.rise * share, sung.off_grid);
    }

    let bleed = verse * SLICE_BLEED;
    let tint = sung.karaoke_tint;
    let front = reveal.width.unwrap_or(row_width * reveal.share);
    // the fill as the words are timed, before `revealed` stretched it to carry the soft edge past
    // the row's ends, so a syllable's first letter starts to glow just as the syllable starts
    let timed = match reveal.width.is_some() && row_width > px(0.) {
        true => front * (row_width / (row_width + reveal.soft)),
        false => front,
    };
    let blur = (verse * GLOW_BLUR).max(GLOW_BLUR_LEAST);
    let pieces = word_pieces(&marks, texts);
    let looks = pieces.iter().map(|(mark, text)| {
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
        let full = reveal.shown && reached - reveal.soft >= width + bleed;
        let partly = reveal.shown && !full && reached > -bleed;
        // a larger letter sits centred on its line, so it rises by what that moves its baseline
        // and grows up from where it stands
        let look = LetterLook {
            text: text.clone(),
            // the letter moves away from its anchor by its exact growth rather than by the
            // stepped size it is drawn at, since one size step moves a letter far from its anchor
            // by a whole pixel or more
            near: mark.anchor + (mark.start - mark.anchor) * (1. + mark.grown),
            drawn,
            size: (drawn != 1.).then(|| sung.size * drawn),
            lift: sung.rise * mark.share + sung.size * BASELINE * (drawn - 1.),
            // A letter that never moves, in a verse kept on the grid, stays hinted on a
            // whole-pixel baseline as the whole row draws it, so it never shifts when a neighbour
            // starts to glow.
            rest: !sung.off_grid && mark.share <= 0. && drawn == 1.,
            halo: (glow > 0.).then(|| (tint.opacity(glow), blur * drawn)),
            // a glowing letter lets some of its glow through
            lit: tint.opacity(1. - GLOW_SEE * (glow / GLOW_MOST).min(1.)),
            full,
            sweep: partly.then(|| (reached * drawn, reveal.soft * drawn)),
        };
        (mark.word, look)
    });

    // the letters keep the unrounded places the shaping gave them, so a letter stands where the
    // whole row draws it however the row lands on the pixel grid
    let row_div = div()
        .relative()
        .flex_none()
        .pixel_snap(false)
        .child(paint(false).invisible());
    match views {
        None => row_div.child(Lettering::new(
            looks.map(|(_, look)| look).collect(),
            bleed,
            rtl,
        )),
        Some((views, line)) => {
            let looks: Vec<(usize, LetterLook)> = looks.collect();
            let words: Vec<AnyElement> = looks
                .chunk_by(|left, right| left.0 == right.0)
                .map(|word| {
                    let letters = word.iter().map(|(_, look)| look.clone()).collect();
                    views.views.place(
                        (views.verse, line, row, word[0].0),
                        letters,
                        bleed,
                        rtl,
                        views.cx,
                    )
                })
                .collect();
            // the sweep crosses the words of the row in one faded layer, over all of them
            let swept = looks
                .into_iter()
                .map(|(_, look)| look)
                .filter(LetterLook::swept_now)
                .collect();
            let sweep = views
                .views
                .sweep((views.verse, line, row), swept, bleed, rtl, views.cx);
            row_div.children(words).child(sweep)
        }
    }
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

/// The spoken unit of every fragment of `plan`, and when each unit is sung. A word written
/// without spaces and timed as one syllable, as Japanese often is, gives each fragment a unit
/// over an even share of its time.
fn spoken_units(plan: &Wrapped, windows: &[Span]) -> (Vec<usize>, Vec<Span>) {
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

/// How far a syllable sung from `start` to `end` has risen at `position`, from 0 to 1, over at
/// least `RISE_LEAST` from the moment the sweep reaches it. It depends only on the position, so a
/// seek lands every word where it belongs.
fn rising(start: Duration, end: Duration, position: Duration) -> f32 {
    let progress = progress_between(start, rise_end((start, end)), position);
    1. - (1. - progress) * (1. - progress)
}

/// When a syllable sung over `sung` has risen all the way.
fn rise_end((start, end): Span) -> Duration {
    end.max(start + Duration::from_secs_f32(RISE_LEAST))
}

/// The opacity at `position` of the glow over a word sung from `start` to `end` whose longest
/// syllable is `held`. Only a hold past `GLOW_SHORT` glows, and the glow fades once the word ends.
pub(super) fn glowing(start: Duration, end: Duration, held: Duration, position: Duration) -> f32 {
    let secs = held.as_secs_f32();
    let weight = ((secs - GLOW_SHORT) / (GLOW_LONG - GLOW_SHORT)).clamp(0., 1.);
    if weight <= 0. || position < start {
        return 0.;
    }
    let sung = end.saturating_sub(start);
    let gone = ease_in_out(progress_between(
        end,
        glow_end((start, end), held),
        position,
    ));
    let longer = ease_in_out(((secs - GLOW_LONG) / (GLOW_LONGEST - GLOW_LONG)).clamp(0., 1.));
    let swell = ease_in_out(progress_between(start, start + sung / 2, position));
    (GLOW * weight + (GLOW_MOST - GLOW) * longer * swell) * (1. - gone)
}

/// When the glow over a word sung over `sung` with a longest syllable of `held` is gone, which is
/// the word's own end for one too short to glow.
fn glow_end((start, end): Span, held: Duration) -> Duration {
    match held.as_secs_f32() > GLOW_SHORT {
        true => {
            let sung = end.saturating_sub(start);
            end + sung.div_f32(3.).min(Duration::from_secs_f32(GLOW_FADE))
        }
        false => end,
    }
}

/// How much larger the `letter`th of the `letters` of a word sung from `start` to `end` is drawn
/// at `position`, 0 at its own size. Only a longest syllable `held` past `SWELL_SHORT` swells.
fn swelling(
    start: Duration,
    end: Duration,
    held: Duration,
    position: Duration,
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
    let settled = swell_end(end, held, along);
    let settle = ease_in_out(progress_between(
        settled - Duration::from_secs_f32(SWELL_SETTLE),
        settled,
        position,
    ));
    SWELL * weight * grow * (1. - settle)
}

/// When a letter standing `along` a word that ends at `end`, from 0 at its start to 1 at its end,
/// is back at its own size. A word whose longest syllable `held` is too short never leaves it.
fn swell_end(end: Duration, held: Duration, along: f32) -> Duration {
    match held.as_secs_f32() > SWELL_SHORT {
        true => {
            end + Duration::from_secs_f32(SWELL_WAVE * along)
                + Duration::from_secs_f32(SWELL_SETTLE)
        }
        false => end,
    }
}

/// When the words of a karaoke text move: from the start of each word until its fill has crossed
/// it, its letters have risen and its glow and swell are gone. The words are told apart as
/// [`karaoke_lane`] draws them.
pub(super) fn sung_stretches(
    parts: &[(String, usize)],
    line_start: Duration,
    words: &[LyricsWord],
    pace: f32,
) -> Vec<Span> {
    let windows = (0..words.len())
        .map(|word| karaoke_window(line_start, words, word))
        .collect::<Vec<_>>();
    let windows = paced(windows, words, pace);
    let (units, moments) = spoken_units(&Wrapped::unmeasured(parts, false), &windows);
    let fragments = parts
        .iter()
        .zip(units)
        .map(|((text, _), unit)| (text.as_str(), unit))
        .collect::<Vec<_>>();
    fragments
        .chunk_by(|(left, was), (right, now)| was == now || !separable(left, right))
        .filter_map(|word| {
            let units = moments.get(word.first()?.1..=word.last()?.1)?;
            let (&(start, _), &last) = (units.first()?, units.last()?);
            let held = units
                .iter()
                .map(|&(start, end)| end.saturating_sub(start))
                .max()?;
            // a word broken over two rows rises in each of them, the last part latest
            let end = rise_end(last)
                .max(glow_end((start, last.1), held))
                .max(swell_end(last.1, held, 1.));
            Some((start, end))
        })
        .collect()
}

#[derive(Clone, Copy, Default)]
struct Reveal {
    shown: bool,
    width: Option<Pixels>,
    share: f32,
    /// How wide the soft edge at the far end of the fill is.
    soft: Pixels,
}

/// How far the karaoke fill has reached across one row at `position`, along one smooth curve
/// through the start and end of every word so it never surges at a word's start. `fit` scales
/// the measured row to the size the verse is drawn at.
fn revealed(
    plan: &Wrapped,
    row: usize,
    windows: &[Span],
    position: Duration,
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

/// The value at `at` of a monotone cubic through the rising (time, value) pairs of `keys`, which
/// never overshoots a key. It is 0 before the first key and the last value after the last.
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

/// A voice behind a line with its other text under it. `plans` holds the measured rows of the two
/// where they need any.
pub(super) fn secondary_lyrics_lane(
    lane: &LyricsLane,
    plans: (Option<&Wrapped>, Option<&Wrapped>),
    line_passed: bool,
    position: Duration,
    voice: Voice,
    sung: &Sung,
) -> gpui::AnyElement {
    let theme = &sung.theme;
    let Stacked { main, under } = sung.reading.lane(lane);
    let passed = line_passed || lane.sung_end().is_some_and(|end| position >= end);
    let active = position >= lane.start && lane.sung_end().is_none_or(|end| position < end);
    // a lane only shows under the line being sung, and a sung lane keeps the colour its fill
    // runs over from then on, so it does not jump when its own singing starts
    let karaoke = sung.karaoke && lane.worded();
    let tint = match (active, passed, karaoke) {
        (_, _, true) => quiet(theme),
        (true, _, false) => theme.foreground,
        (false, true, false) => quiet(theme).opacity(PAST),
        (false, false, false) => quiet(theme).opacity(AHEAD),
    };
    let singing = karaoke.then_some(position);
    let lyrics =
        still_lyrics_lane(main, plans.0, lane.start, singing, voice, sung).text_color(tint);
    div()
        .flex()
        .flex_col()
        .when(hugs_end(voice, sung.mirrored), |this| {
            this.items_end().text_right()
        })
        .child(lyrics)
        .children(
            under.map(|under| under_lyrics_lane(under, plans.1, lane.start, singing, voice, sung)),
        )
        .into_any_element()
}

/// The other text of a line or of a voice behind it, small beneath the main one. It fills along
/// with that one while `singing` holds the position.
pub(super) fn under_lyrics_lane(
    wording: Wording,
    plan: Option<&Wrapped>,
    start: Duration,
    singing: Option<Duration>,
    voice: Voice,
    sung: &Sung,
) -> Div {
    let sung = Sung {
        pace: sung.under_pace,
        ..*sung
    };
    still_lyrics_lane(wording, plan, start, singing, voice, &sung).text_color(quiet(&sung.theme))
}

/// The translation of a line, when translation is shown and the line has one.
pub(super) fn selected_translation(translated: Option<&str>, show: bool) -> Option<String> {
    let translated = translated?;
    show.then(|| translated.to_owned())
}

/// A translation under a line, set like the text under it but in the regular
/// weight. The translation reads right to left, so rows `lyrics_wrap_rows`
/// already broke are laid out one line each and never wrap again, and a line
/// without rows sits against the right edge.
pub(super) fn translation_lyrics_lane(
    text: String,
    rows: Option<&[SharedString]>,
    size: Pixels,
    theme: &ui::Theme,
) -> Div {
    let lane = div()
        .text_size(size)
        .text_color(quiet(theme))
        .emphasis(Emphasis::Plain);
    match rows {
        Some(rows) => lane.flex().flex_col().children(rows.iter().map(|row| {
            div()
                .w_full()
                .whitespace_nowrap()
                .text_right()
                .child(row.clone())
        })),
        None => lane
            .when(has_right_to_left(&text), |this| this.text_right())
            .child(SharedString::from(text)),
    }
}

/// A text at the size of a lane, which holds still while the line above it grows and rises. Its
/// words fill up to the position in `singing`, and `plan` holds its rows once they are measured.
fn still_lyrics_lane(
    wording: Wording,
    plan: Option<&Wrapped>,
    start: Duration,
    singing: Option<Duration>,
    voice: Voice,
    sung: &Sung,
) -> Div {
    let size = sung.lane;
    let still = Sung {
        glow: false,
        fit: 1.,
        size,
        verse: size,
        rise: px(0.),
        swell: false,
        off_grid: false,
        ..*sung
    };
    div()
        .text_size(size)
        .child(match (singing, wording.words, plan) {
            (Some(position), Some(words), plan) => {
                let plan = plan.map_or_else(
                    || Cow::Owned(loose_plan(wording.text, words)),
                    Cow::Borrowed,
                );
                karaoke_lane(&plan, start, words, position, voice, &still, None).into_any_element()
            }
            (_, _, Some(plan)) => fixed_lyrics_lane(&plan.text, voice, &still).into_any_element(),
            _ => SharedString::from(wording.text.to_owned()).into_any_element(),
        })
}

/// A fingerprint of a font name, so the sheet notices a change of font without keeping a copy.
pub(super) fn font_key(font: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    font.hash(&mut hasher);
    hasher.finish()
}

fn karaoke_window(line_start: Duration, words: &[LyricsWord], index: usize) -> Span {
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
fn letters_in(word: &LyricsWord) -> usize {
    word.text.trim().chars().count().max(1)
}

/// The fastest the karaoke fill may run through the text `of` picks from each of `lines`, in
/// letters a second: `PACE_HEADROOM` times the pace of the song's median word, and never below
/// `PACE_LEAST`. Lyrics without word timings set no limit.
pub(super) fn pace_limit<'a>(
    lines: &'a [LyricsLine],
    of: impl Fn(&'a LyricsLine) -> Option<Wording<'a>>,
) -> f32 {
    let mut paces = lines
        .iter()
        .filter_map(|line| Some((line.start, of(line)?.words?)))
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
fn paced(windows: Vec<Span>, words: &[LyricsWord], pace: f32) -> Vec<Span> {
    if !pace.is_finite() {
        return windows;
    }
    let mut free = Duration::ZERO;
    windows
        .into_iter()
        .zip(words)
        .map(|((start, end), word)| {
            let begin = start.max(free).min(start + PACE_LAG);
            let least = Duration::from_secs_f32(letters_in(word) as f32 / pace);
            let finish = (begin + least).min(end + PACE_LAG).max(end).max(begin);
            free = finish;
            (begin, finish)
        })
        .collect()
}

fn karaoke_parts(line: &str, words: &[LyricsWord]) -> Vec<(String, usize)> {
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

fn spaced_words(words: &[LyricsWord]) -> Vec<(String, usize)> {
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

/// How far along a change that started `at` and lasts `span` is, from 0 to 1, asking for frames
/// while it runs.
pub(super) fn elapsed(at: Instant, span: Duration, window: &mut Window) -> f32 {
    let progress =
        (at.elapsed().as_secs_f32() / span.as_secs_f32().max(f32::EPSILON)).clamp(0., 1.);
    if progress < 1. {
        window.request_animation_frame();
    }
    progress
}

/// How far along a transition of `Motion::Base` that started `at` is, eased.
pub(super) fn ramp(at: Instant, window: &mut Window) -> f32 {
    ease_out_expo(elapsed(at, Motion::Base.span(), window))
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

pub(super) fn lyrics_parts(line: &str, words: Option<&[LyricsWord]>) -> Vec<(String, usize)> {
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

/// Everything a line needs to lay out and light up, measured once per width.
#[derive(Clone, Default)]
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
    /// letter from the row's reading start and the first and last fragment it spans. A letter
    /// spans two fragments when one glyph joins syllables timed apart, and it is timed by the
    /// last. A right-to-left row is cut only between fragments, since its letters are not
    /// measured one by one.
    pub(super) cells: Vec<Vec<(Pixels, usize, usize)>>,
    /// The text of every cell in `cells`, a cluster the shaper draws as one letter or, in a
    /// right-to-left row, a whole fragment.
    pub(super) letters: Vec<Vec<SharedString>>,
}

impl Wrapped {
    /// The fragments of `parts` and the word each is spoken in, not yet measured or broken into
    /// rows.
    fn unmeasured(parts: &[(String, usize)], rtl: bool) -> Self {
        Self {
            fragments: parts
                .iter()
                .map(|(text, _)| SharedString::from(text.clone()))
                .collect(),
            spoken: parts.iter().map(|(_, word)| *word).collect(),
            rtl,
            ..Self::default()
        }
    }
}

/// Measures `parts` in the weight verses are set in and breaks them into rows of `width`.
pub(super) fn lyrics_wrap_rows(
    parts: &[(String, usize)],
    font_size: Pixels,
    width: Pixels,
    window: &mut Window,
) -> Option<Wrapped> {
    weighted_wrap_rows(parts, font_size, Emphasis::Lyric.weight(), width, window)
}

fn weighted_wrap_rows(
    parts: &[(String, usize)],
    font_size: Pixels,
    weight: FontWeight,
    width: Pixels,
    window: &mut Window,
) -> Option<Wrapped> {
    if width <= px(0.) {
        return None;
    }

    let mut style = window.text_style();
    style.font_weight = weight;
    // one shaped line per verse rather than one per fragment: a line of wide
    // characters is a shaping call each otherwise, and the widths that come back
    // this way also carry the kerning across a boundary
    let whole = SharedString::from(
        parts
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<String>(),
    );
    let plan = Wrapped::unmeasured(parts, right_to_left(&whole));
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
            let glyphs = shaped
                .runs
                .iter()
                .flat_map(|run| &run.glyphs)
                .map(|glyph| (glyph.index, glyph.position.x))
                .collect::<Vec<_>>();
            let ltr = Shaped::Ltr(&shaped.text, glyphs, shaped.width);
            return Some(wrap_rows(plan, parts, ltr, width));
        }
    };
    Some(wrap_rows(plan, parts, Shaped::Rtl(widths, marks), width))
}

/// Pre-measured RTL fragments or a shaped LTR line passed to `wrap_rows`.
enum Shaped<'a> {
    Rtl(Vec<Pixels>, Vec<Vec<Pixels>>),
    Ltr(&'a str, Vec<(usize, Pixels)>, Pixels),
}

/// Breaks shaped fragments into rows and joins characters that share a glyph within a word.
fn wrap_rows(plan: Wrapped, parts: &[(String, usize)], line: Shaped<'_>, width: Pixels) -> Wrapped {
    let (widths, marks) = match line {
        Shaped::Rtl(widths, marks) => (widths, marks),
        Shaped::Ltr(whole, mut glyphs, line_width) => {
            group_graphemes(whole, &mut glyphs, line_width);
            let x = |index: usize| glyph_start(&glyphs, index, whole.len(), line_width);
            let mut widths = Vec::with_capacity(parts.len());
            let mut marks = Vec::with_capacity(parts.len());
            let mut at = 0;
            let mut left = x(0);
            for (text, _) in parts {
                marks.push(
                    text.char_indices()
                        .map(|(char_at, _)| x(at + char_at) - left)
                        .collect::<Vec<_>>(),
                );
                at += text.len();
                let right = x(at);
                widths.push(right - left);
                left = right;
            }
            (widths, marks)
        }
    };
    let breaks = plan
        .fragments
        .iter()
        .enumerate()
        .map(|(index, fragment)| match index.checked_sub(1) {
            Some(previous) => {
                separable(&plan.fragments[previous], fragment)
                    || hyphen_joins(&plan.fragments[previous], fragment)
            }
            None => true,
        })
        .collect::<Vec<_>>();
    let rows = wrap_fragment_widths(&widths, &breaks, width);
    let text = rows
        .iter()
        .map(|row| {
            SharedString::from(
                parts[row.clone()]
                    .iter()
                    .map(|(piece, _)| piece.as_str())
                    .collect::<String>(),
            )
        })
        .collect::<Vec<_>>();
    let (cells, letters) = rows
        .iter()
        .map(|row| {
            let mut cells: Vec<(Pixels, usize, usize)> = Vec::new();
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
                    let same = |end: usize| end == index || !separable(&parts[end].0, text);
                    match (cells.last_mut(), letters.last_mut()) {
                        (Some((last, _, end)), Some(previous)) if at <= *last && same(*end) => {
                            *end = index;
                            previous.push_str(letter);
                        }
                        _ => {
                            cells.push((at, index, index));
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

    Wrapped {
        cells,
        letters,
        spans: word_spans(&plan.spoken, &widths),
        rows,
        widths,
        text,
        ..plan
    }
}

/// Groups shaped LTR glyphs into monotonic grapheme clusters, splitting stray marks off spaces.
fn group_graphemes(text: &str, glyphs: &mut Vec<(usize, Pixels)>, width: Pixels) {
    if text.is_ascii() {
        return;
    }
    let shaped: std::collections::HashSet<_> = glyphs.iter().map(|g| g.0).collect();
    let (mut starts, mut stray, mut after_space) = (Vec::new(), Vec::new(), false);
    for (start, grapheme) in text.grapheme_indices(true) {
        let spaces = grapheme.len() - grapheme.trim_start().len();
        if start == 0 || after_space || spaces > 0 || shaped.contains(&start) {
            starts.push(start);
        }
        if spaces > 0 && spaces < grapheme.len() {
            starts.push(start + spaces);
            stray.push(start + spaces);
        }
        after_space = grapheme.ends_with(char::is_whitespace);
    }
    let mut groups: Vec<(usize, usize, Pixels)> = Vec::new();
    for (index, x) in glyphs.drain(..) {
        let mut first = starts[starts.partition_point(|&start| start <= index) - 1];
        let (mut last, mut left_x) = (first, x);
        while let Some((left, right, px)) = groups.pop_if(|&mut (_, right, _)| right >= first) {
            (first, last, left_x) = (first.min(left), last.max(right), px);
        }
        groups.push((first, last, left_x));
    }
    glyphs.extend(groups.into_iter().map(|(first, _, x)| (first, x)));
    for index in stray {
        let at = glyphs.partition_point(|&(start, _)| start < index);
        let next = |i| glyphs.get(i).map_or(width, |&(_, x)| x);
        if glyphs.get(at).is_none_or(|&(start, _)| start != index) {
            glyphs.insert(at, (index, next(at)));
        } else if at > 0 && glyphs[at].1 <= glyphs[at - 1].1 {
            glyphs[at].1 = next(at + 1);
        }
    }
    glyphs.iter_mut().rev().fold(width, |right, (_, x)| {
        *x = right.min(*x);
        *x
    });
}

/// Where the glyph that draws the letter at byte `index` of a left-to-right line starts, given
/// each glyph's first byte and left edge in order. A letter drawn inside another's glyph, like the
/// "l" of an "fl" ligature, starts where that glyph does, so the ligature stays one cell. A
/// cluster drawn as several glyphs that share its first byte starts at the first of them.
fn glyph_start(glyphs: &[(usize, Pixels)], index: usize, len: usize, width: Pixels) -> Pixels {
    if index >= len {
        return width;
    }
    let cluster = match glyphs.partition_point(|&(start, _)| start <= index) {
        0 => return glyphs.first().map_or(px(0.), |&(_, x)| x),
        after => glyphs[after - 1].0,
    };
    glyphs[glyphs.partition_point(|&(start, _)| start < cluster)].1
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

pub(super) fn progress_between(start: Duration, end: Duration, position: Duration) -> f32 {
    if position < start {
        return 0.;
    }
    if position >= end {
        return 1.;
    }
    let span = (end - start).as_secs_f32();
    ((position - start).as_secs_f32() / span).clamp(0., 1.)
}

/// The instrumental break before line `index`, or after the last line when `index` is one past it,
/// in a song `total` long. A pause shorter than `INSTRUMENTAL_BREAK` is none.
pub(super) fn instrumental_break(
    lines: &[LyricsLine],
    index: usize,
    total: Duration,
) -> Option<Range<Duration>> {
    let end = lines.get(index).map_or(total, |line| line.start);
    let start = match index.checked_sub(1).map(|before| &lines[before]) {
        None => Duration::ZERO,
        Some(last) if index == lines.len() => vocals_end(last, total)?,
        Some(before) => before.sung_end().unwrap_or(before.start),
    };
    (!lines.is_empty() && end.saturating_sub(start) >= INSTRUMENTAL_BREAK).then_some(start..end)
}

/// When the singing of a sheet's `last` line ends in a song `total` long, or `None` when the sheet
/// does not say, as one that only times where its lines and words start does not.
fn vocals_end(last: &LyricsLine, total: Duration) -> Option<Duration> {
    // A line closed along with the song says nothing of when its last word ends.
    let closed = last.end.filter(|end| *end + CLOSED_WITH_SONG < total);
    let unended = last
        .words
        .iter()
        .flatten()
        .rfind(|word| !word.text.trim().is_empty())
        .is_some_and(|word| word.end <= word.start);
    last.sung_end()
        .filter(|_| !unended)
        .max(closed)
        .filter(|end| *end > last.start)
}

/// The line the instrumental break playing at `position` comes before, one past the last line for
/// the break that ends a song `total` long.
pub(super) fn active_instrumental(
    lines: &[LyricsLine],
    position: Duration,
    total: Duration,
) -> Option<usize> {
    let next = (lines.iter().position(|line| line.start > position)).unwrap_or(lines.len());
    instrumental_break(lines, next, total)
        .is_some_and(|span| position >= span.start)
        .then_some(next)
}

pub(super) fn lyric_row_count(lines: &[LyricsLine], total: Duration) -> usize {
    line_row(lines, lines.len(), total)
}

/// The row line `index` stands at, counting the breaks up to it.
fn line_row(lines: &[LyricsLine], index: usize, total: Duration) -> usize {
    index
        + (0..=index)
            .filter(|line| instrumental_break(lines, *line, total).is_some())
            .count()
}

pub(super) fn active_lyrics_row(
    lines: &[LyricsLine],
    position: Duration,
    total: Duration,
) -> Option<usize> {
    if let Some(index) = sung_line(lines, position, total) {
        return Some(line_row(lines, index, total));
    }
    match active_instrumental(lines, position, total) {
        Some(index) => line_row(lines, index, total).checked_sub(1),
        // nothing is sung yet, and the sheet stands at its first line
        None => (!lines.is_empty()).then_some(0),
    }
}

pub(super) fn sung_line(
    lines: &[LyricsLine],
    position: Duration,
    total: Duration,
) -> Option<usize> {
    match active_instrumental(lines, position, total) {
        Some(_) => None,
        None => lyrics::active(lines, position),
    }
}

pub(super) fn lanes_room(
    lanes: &[LyricsLane],
    reading: Reading,
    size: Pixels,
    leading: Pixels,
    width: Pixels,
    window: &mut Window,
) -> Pixels {
    let rows = lanes
        .iter()
        .map(|lane| {
            let Stacked { main, under } = reading.lane(lane);
            let main = wrapped_rows(main.text, size, width, window);
            let under = under.map_or(0, |under| wrapped_rows(under.text, size, width, window));
            main + under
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
) -> gpui::AnyElement {
    if shift == px(0.) && !margined {
        return row.into_any_element();
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .items_start()
        .child(row.top(shift))
        .into_any_element()
}

/// The bounds the sheet's scroll handle holds for its rows, which read as none at all while they
/// still describe the sheet shown before this one. `slots` says where each row stood among the
/// children last frame, and a row past them is the child at its own position.
#[derive(Clone, Copy)]
pub(super) struct LaidRows<'a> {
    scroll: &'a ScrollHandle,
    stale: bool,
    slots: &'a [RowSlot],
}

/// Where a row of the sheet stood among the scroller's children: the child it was drawn in, how
/// far down that child it began, and its height when it was given one rather than measured.
#[derive(Clone, Copy)]
pub(super) struct RowSlot {
    pub(super) child: usize,
    pub(super) top: Pixels,
    pub(super) height: Option<Pixels>,
}

impl<'a> LaidRows<'a> {
    pub(super) fn new(scroll: &'a ScrollHandle, stale: bool, slots: &'a [RowSlot]) -> Self {
        Self {
            scroll,
            stale,
            slots,
        }
    }

    /// Where layout put `row` last frame, or `None` before this sheet's rows have been laid out.
    pub(super) fn row(&self, row: usize) -> Option<Bounds<Pixels>> {
        if self.stale {
            return None;
        }
        let Some(slot) = self.slots.get(row) else {
            return self.scroll.bounds_for_item(row);
        };
        let child = self.scroll.bounds_for_item(slot.child)?;
        Some(Bounds::new(
            point(child.origin.x, child.origin.y + slot.top),
            size(child.size.width, slot.height.unwrap_or(child.size.height)),
        ))
    }

    /// Where `row` stands in `view` once drawn `shift` away from where layout put it.
    pub(super) fn place(&self, row: usize, view: Bounds<Pixels>, shift: Pixels) -> Option<Place> {
        let height = view.size.height;
        let item = self.row(row)?;
        if height <= px(0.) {
            return None;
        }
        let top = item.origin.y - view.origin.y + self.scroll.offset().y + shift;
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

    /// How far out of focus `row` is drawn `drift` away from its place, from 0 at the pinned line
    /// to 1 at an edge of `view`. A row not laid out yet is hazed in full, so it comes in hazed
    /// rather than sharp for a frame.
    pub(super) fn softness(
        &self,
        row: usize,
        view: Bounds<Pixels>,
        margin: Pixels,
        drift: Pixels,
    ) -> f32 {
        let Some(place) = self.place(row, view, drift) else {
            return 1.;
        };
        // `view` may stop above a translucent bar, and the rows under it still show through
        if place.top + place.height + margin < px(0.)
            || place.top - margin > self.scroll.bounds().size.height
        {
            return 0.;
        }
        place.travel.abs().powf(HAZE)
    }

    /// How far along `view` `row` rests, counted so the rows coming in move last.
    pub(super) fn along(&self, row: usize, view: Bounds<Pixels>, downward: bool) -> f32 {
        let Some(place) = self.place(row, view, px(0.)) else {
            return 0.;
        };
        match downward {
            true => place.along,
            false => 1. - place.along,
        }
    }
}

pub(super) struct Place {
    pub(super) top: Pixels,
    pub(super) height: Pixels,
    pub(super) travel: f32,
    pub(super) along: f32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Drag {
    pub(super) step: Pixels,
    pub(super) beat: f32,
    /// How much of the sheet's movement the last row skips.
    pub(super) trail: f32,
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

/// A row's blur rounded to the nearest `HAZE_STEP`.
pub(super) fn stepped(blur: Pixels) -> Pixels {
    HAZE_STEP * (blur / HAZE_STEP).round()
}

pub(super) fn line_has_passed(line: &LyricsLine, position: Duration) -> bool {
    line.sung_end().is_some_and(|end| position >= end)
}

/// When a line's own words end, leaving out the backing vocals under it. A line that is no
/// longer the one being sung shows none of its lanes, so only its own words keep it lit.
pub(super) fn own_sung_end(line: &LyricsLine) -> Option<Duration> {
    line.words
        .as_ref()
        .and_then(|words| words.iter().rev().find(|word| !word.text.trim().is_empty()))
        .map(|word| word.end.max(word.start).max(line.start))
        .or(line.end)
}

/// How long a line keeps its karaoke after its own words end: a paced fill may finish up to
/// `PACE_LAG` late, and a swollen letter settles after that, before the line is drawn plain.
pub(super) fn karaoke_tail() -> Duration {
    (PACE_LAG + Duration::from_secs_f32(SWELL_SETTLE + SWELL_WAVE)).max(Motion::Control.span())
}

pub(super) fn primary_karaoke_visible(line: &LyricsLine, active: bool, position: Duration) -> bool {
    active
        || (position >= line.start
            && own_sung_end(line).is_some_and(|end| position < end + karaoke_tail()))
}

/// How far the sung letters of a line have faded, from 0 while it is sung to 1.
pub(super) fn primary_karaoke_fade(line: &LyricsLine, active: bool, position: Duration) -> f32 {
    if active {
        return 0.;
    }
    own_sung_end(line).map_or(0., |end| {
        progress_between(end, end + Motion::Control.span(), position)
    })
}

/// The colour of a line's sung letters at `position`. They lie over the line's own letters, so
/// a lit layer in the line's translucent colour would double it, and it fades out instead.
pub(super) fn karaoke_tint(
    line: &LyricsLine,
    active: bool,
    position: Duration,
    theme: &ui::Theme,
) -> gpui::Hsla {
    theme
        .foreground
        .opacity(1. - primary_karaoke_fade(line, active, position))
}

pub(super) fn background_line_singing(line: &LyricsLine, active: bool, position: Duration) -> bool {
    !active && position >= line.start && own_sung_end(line).is_some_and(|end| position < end)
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
pub(super) fn reads_right_to_left(lyrics: &music::Lyrics, reading: Reading) -> bool {
    let lean = |text: &str| match unicode_bidi::get_base_direction(text) {
        Direction::Rtl => 1,
        Direction::Ltr => -1,
        Direction::Mixed => 0,
    };
    let leaning: i32 = match lyrics {
        music::Lyrics::Plain { text, romanized } => (reading.plain(text, romanized.as_ref()))
            .map(|line| lean(line.main.text))
            .sum(),
        music::Lyrics::Synced { lines } => (lines.iter())
            .map(|line| lean(reading.line(line).main.text))
            .sum(),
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

/// Joins consecutive cells of any word marked `whole` into one shaped piece so right-to-left,
/// cursive and top-bar scripts keep their letter joins intact across syllables and swell.
fn word_pieces(marks: &[Mark], texts: &[SharedString]) -> Vec<(Mark, SharedString)> {
    let mut pieces: Vec<(Mark, SharedString)> = Vec::with_capacity(marks.len());
    for (mark, text) in marks.iter().zip(texts) {
        match pieces.last_mut() {
            Some((last, joined)) if last.whole && last.word == mark.word => {
                last.start = last.start.min(mark.start);
                last.end = last.end.max(mark.end);
                // a joined word swells only as far as all of its letters do
                last.grown = last.grown.min(mark.grown);
                *joined = SharedString::from(format!("{joined}{text}"));
            }
            _ => pieces.push((*mark, text.clone())),
        }
    }
    pieces
}

/// Whether `text` has letters that join across grapheme clusters within a word. That covers
/// right-to-left scripts, cursive ones like Mongolian, and top-bar ones like Devanagari, Bengali,
/// Gurmukhi and Tibetan, whose bar breaks when its clusters are shaped or swollen apart.
fn joins_across_clusters(text: &str) -> bool {
    has_right_to_left(text)
        || text.chars().any(|letter| {
            matches!(
                letter,
                // Devanagari, Bengali, Gurmukhi
                '\u{0900}'..='\u{0A7F}'
                // Tibetan
                | '\u{0F00}'..='\u{0FFF}'
                // Mongolian
                | '\u{1800}'..='\u{18AF}'
                // Vedic Extensions
                | '\u{1CD0}'..='\u{1CFF}'
                // Phags-pa, Devanagari Extended
                | '\u{A840}'..='\u{A87F}'
                | '\u{A8E0}'..='\u{A8FF}'
                // Devanagari Extended-A
                | '\u{11B00}'..='\u{11B5F}'
            )
        })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::px;
    use music::{LyricsLine, LyricsWord};
    use ui::{Motion, Springs};

    use super::{
        Mark, Wrapped, group_graphemes, joins_across_clusters, lyrics_parts, risen_row,
        spoken_units, word_pieces, wrap_rows,
    };
    use super::{
        Span, glowing, paced, revealed, rising, separable, sung_stretches, swelling, word_spans,
    };
    use super::{
        active_lyrics_row, anchored_lyrics_offset, background_line_singing, glyph_start,
        instrumental_break, karaoke_parts, karaoke_tail, karaoke_window, lag_spring,
        line_has_passed, line_row, lyric_row_count, plain_lyrics_fragments, primary_karaoke_fade,
        primary_karaoke_visible, sung_line, wrap_fragment_widths,
    };

    fn secs(at: u64) -> Duration {
        Duration::from_secs(at)
    }

    fn line(start: u64, end: u64, text: &str) -> LyricsLine {
        LyricsLine {
            start: secs(start),
            end: Some(secs(end)),
            text: text.to_owned(),
            ..Default::default()
        }
    }

    /// A line from `start` to `end` seconds sung as one word that ends at `sung`.
    fn worded(start: u64, end: u64, sung: u64, text: &str) -> LyricsLine {
        LyricsLine {
            words: Some(vec![LyricsWord {
                start: secs(start),
                end: secs(sung),
                text: text.to_owned(),
            }]),
            ..line(start, end, text)
        }
    }

    /// Everything about a sung row that moves with the song, for a line of `words` 10 px wide each.
    fn pose(parts: &[(String, usize)], words: &[LyricsWord], position: Duration) -> Vec<f32> {
        let mut plan = Wrapped::unmeasured(parts, false);
        plan.widths = vec![px(10.); parts.len()];
        plan.spans = word_spans(&plan.spoken, &plan.widths);
        plan.rows = std::iter::once(0..parts.len()).collect();
        let windows: Vec<Span> = (0..words.len())
            .map(|word| karaoke_window(Duration::ZERO, words, word))
            .collect();
        let windows = paced(windows, words, 10.);
        let reveal = revealed(&plan, 0, &windows, position, px(20.), 1.);
        let mut pose = vec![reveal.width.unwrap_or_default().as_f32()];
        for group in parts.chunk_by(|a, b| a.1 == b.1 || !separable(&a.0, &b.0)) {
            let (first, last) = (group[0].1, group[group.len() - 1].1);
            let (start, end) = (windows[first].0, windows[last].1);
            let held = windows[first..=last]
                .iter()
                .map(|&(start, end)| end - start)
                .max()
                .unwrap();
            pose.push(rising(start, end, position));
            pose.push(glowing(start, end, held, position));
            pose.extend((0..4).map(|at| swelling(start, end, held, position, at, 4)));
        }
        pose
    }

    #[test]
    fn a_sheet_only_sleeps_while_nothing_of_a_sung_line_moves() {
        let timed = |text: &str, start: u64, end: u64| LyricsWord {
            text: text.into(),
            start: Duration::from_millis(start),
            end: Duration::from_millis(end),
        };
        // a quick word, a rest, a held one, two syllables written together and a rushed end
        let words = [
            timed("so ", 500, 700),
            timed("long ", 3000, 5600),
            timed("ev", 8000, 8900),
            timed("er ", 9000, 9100),
            timed("gone", 12000, 12050),
        ];
        let parts = lyrics_parts("so long ever gone", Some(&words));
        let stretches = sung_stretches(&parts, Duration::ZERO, &words, 10.);
        let moves = |at: Duration| (stretches.iter()).any(|&(start, end)| start <= at && at <= end);
        let at = |step: u64| Duration::from_millis(step * 5);
        let mut slept = 0;
        for step in 0..3000 {
            if moves(at(step)) || moves(at(step + 1)) {
                continue;
            }
            slept += 1;
            let (now, next) = (
                pose(&parts, &words, at(step)),
                pose(&parts, &words, at(step + 1)),
            );
            // a held fill still rounds a millionth of a pixel apart
            let moved = now.iter().zip(&next).any(|(a, b)| (a - b).abs() > 1e-3);
            assert!(!moved, "{now:?} moved to {next:?} at {:?}", at(step));
        }
        assert!(slept > 800, "only slept through {slept} of 3000 steps");
    }

    #[test]
    fn a_long_instrumental_pause_gets_its_own_lyrics_row() {
        let lines = [line(2, 5, "first"), line(12, 15, "second")];
        let total = secs(16);

        assert_eq!(lyric_row_count(&lines, total), 3);
        assert_eq!(line_row(&lines, 0, total), 0);
        assert_eq!(line_row(&lines, 1, total), 2);
        assert_eq!(active_lyrics_row(&lines, secs(8), total), Some(1));
        assert_eq!(active_lyrics_row(&lines, secs(13), total), Some(2));
    }

    #[test]
    fn a_long_outro_gets_its_own_lyrics_row_until_the_song_ends() {
        let lines = [line(2, 5, "first"), line(6, 9, "second")];
        let total = secs(20);

        assert_eq!(lyric_row_count(&lines, total), 3);
        assert_eq!(active_lyrics_row(&lines, secs(8), total), Some(1));
        for at in [9, 15, 20, 21] {
            assert_eq!(active_lyrics_row(&lines, secs(at), total), Some(2));
            assert_eq!(sung_line(&lines, secs(at), total), None);
        }
        // a short outro and a song of no known length have none
        for total in [secs(13), Duration::ZERO] {
            assert_eq!(lyric_row_count(&lines, total), 2);
            assert_eq!(sung_line(&lines, secs(12), total), Some(1));
        }
    }

    #[test]
    fn an_outro_starts_once_the_last_word_is_known_to_have_ended() {
        let total = secs(60);
        let outro = |last: LyricsLine| instrumental_break(&[last], 1, total);

        // closed along with the song, so the word says when the voice ends
        assert_eq!(outro(worded(2, 60, 9, "held")), Some(secs(9)..total));
        assert_eq!(outro(worded(2, 59, 9, "held")), Some(secs(9)..total));
        // closed earlier, so the line does
        assert_eq!(outro(worded(2, 12, 9, "held")), Some(secs(12)..total));
        // a last word or line without an end may be held for any time
        let open = |last: LyricsLine| LyricsLine { end: None, ..last };
        assert_eq!(outro(open(worded(2, 2, 2, "held"))), None);
        assert_eq!(outro(open(line(2, 2, "held"))), None);
    }

    #[test]
    fn word_timing_exposes_a_pause_hidden_by_the_line_end() {
        let lines = [worded(2, 12, 5, "first"), line(12, 15, "second")];

        assert_eq!(lyric_row_count(&lines, secs(16)), 3);
        assert_eq!(active_lyrics_row(&lines, secs(8), secs(16)), Some(1));
        assert!(line_has_passed(&lines[0], secs(8)));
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

        let fragments = karaoke_parts(text, &words)
            .into_iter()
            .map(|(text, _)| text)
            .collect::<Vec<_>>();

        assert_eq!(fragments.concat(), text);
        assert_eq!(fragments, text.split_inclusive(' ').collect::<Vec<_>>());
    }

    #[test]
    fn plain_lyrics_keep_spacing_in_breakable_fragments() {
        let fragments = plain_lyrics_fragments("Ладони полны слёзок, но время");

        assert_eq!(fragments.concat(), "Ладони полны слёзок, но время");
        assert_eq!(fragments, ["Ладони ", "полны ", "слёзок, ", "но ", "время"]);
    }

    #[test]
    fn a_letter_inside_a_ligature_starts_where_the_ligature_does() {
        // "floor" shaped with an "fl" ligature: glyphs start at "fl", "o", "o" and "r"
        let glyphs = [(0, px(0.)), (2, px(20.)), (3, px(32.)), (4, px(44.))];
        let starts = (0..=5)
            .map(|index| glyph_start(&glyphs, index, 5, px(52.)))
            .collect::<Vec<_>>();

        assert_eq!(starts, [px(0.), px(0.), px(20.), px(32.), px(44.), px(52.)]);
    }

    #[test]
    fn a_cluster_of_several_glyphs_starts_at_its_first() {
        // "e" with a combining accent shaped as two glyphs that share the cluster's first byte
        let glyphs = [(0, px(0.)), (1, px(10.)), (1, px(17.)), (4, px(20.))];

        assert_eq!(glyph_start(&glyphs, 1, 5, px(30.)), px(10.));
        assert_eq!(glyph_start(&glyphs, 2, 5, px(30.)), px(10.));
    }

    fn wrap_ltr(parts: &[(String, usize)], glyphs: &[(usize, f32)], w: (f32, f32)) -> Wrapped {
        let whole: String = parts.iter().map(|(s, _)| s.as_str()).collect();
        let glyphs = glyphs.iter().map(|&(i, x)| (i, px(x))).collect();
        let line = super::Shaped::Ltr(&whole, glyphs, px(w.0));
        wrap_rows(Wrapped::unmeasured(parts, false), parts, line, px(w.1))
    }

    fn row_word_spans(plan: &Wrapped, unit: &dyn Fn(usize) -> usize) -> Vec<(usize, usize)> {
        let spans = std::cell::RefCell::new(Vec::new());
        let sung = super::Sung {
            karaoke: true,
            lane: px(0.),
            reading: super::Reading::default(),
            theme: ui::Theme::dark(),
            karaoke_tint: gpui::black(),
            rise: px(0.),
            rise_steps: 1.,
            swell: false,
            off_grid: false,
            glow: false,
            pace: 0.,
            under_pace: 0.,
            fit: 1.,
            size: px(16.),
            verse: px(16.),
            mirrored: false,
        };
        let letters = super::Letters {
            rise: &|_, _| 0.,
            glow: &|first, last| {
                spans.borrow_mut().push((first, last));
                0.
            },
            swell: &|_, _, _, _| 0.,
            swells: &|_, _| false,
            unit,
        };
        let reveal = super::Reveal::default();
        let _ = risen_row(plan, 0, reveal, &|_| gpui::div(), letters, &sung, None);
        spans.into_inner()
    }

    #[test]
    fn karaoke_groups_shaped_grapheme_clusters() {
        // Hindi matras, CoreText Indic reordering, ligated conjuncts, and overlapping clusters.
        for (text, idx, expected) in [
            ("க்ஷா", &[0, 9][..], &[0, 0][..]),
            ("किकाक्षी", &[3, 0, 6, 9, 12, 21], &[0, 0, 6, 6, 12, 12]),
            ("ਤੇ ਪ੍ਰਿਯ", &[0, 3, 6, 16, 7, 19], &[0, 0, 6, 7, 7, 19]),
            ("ಅಧರ್ಮ", &[0, 3, 12, 6], &[0, 3, 6, 6]),
            ("அக்ஷே", &[0, 12, 3], &[0, 3, 3]),
            ("අප්‍රෙ", &[0, 15, 3], &[0, 3, 3]),
            ("कार्तिक", &[0, 3, 15, 12, 6, 18], &[0, 0, 6, 6, 6, 18]),
            ("ਪ੍ਰੇਮ", &[0, 9, 12], &[0, 0, 12]),
            ("ಪ್ರೇಮ", &[0, 3, 9, 12], &[0, 0, 0, 12]),
            ("ප්‍රාණ", &[0, 12, 15], &[0, 0, 15]),
            (
                "ಸ್ವಾತಂತ್ರ್ಯ",
                &[0, 3, 12, 15, 18, 21, 27],
                &[0, 0, 12, 12, 18, 18, 18],
            ),
            ("aéêë", &[0, 3, 1, 5, 3], &[0, 1, 1, 1, 1]),
        ] {
            let mut g = (0..).zip(idx).map(|(k, &i)| (i, px(k as f32))).collect();
            group_graphemes(text, &mut g, px(idx.len() as f32));
            let at = |k| g[g.partition_point(|&(_, x)| x <= px(k as f32)) - 1].0;
            let got: Vec<_> = (0..idx.len()).map(at).collect();
            assert_eq!(got, expected, "{text}");
        }
    }

    #[test]
    fn cursive_and_top_bar_scripts_join_whole_in_risen_rows() {
        for joined in ["तुमसे", "বাংলা", "ਪੰਜਾਬੀ", "བོད་", "ᠮᠣᠩᠭᠣᠯ", "حبيبي", "שלום"]
        {
            assert!(joins_across_clusters(joined), "{joined}");
        }
        for separate in ["hello", "Привет", "日本語", "한국어", "தமிழ்", "ಕನ್ನಡ"]
        {
            assert!(!joins_across_clusters(separate), "{separate}");
        }

        // Mixed LTR + Arabic word ("Oh " + "حبي" + "بي") and Hindi word ("तु" + "म" + "से") stay
        // whole across syllables and swell uniformly, while Latin stays per letter.
        let mark = |word, start, end, grown, whole| Mark {
            word,
            start: px(start),
            end: px(end),
            anchor: px(0.),
            share: 1.,
            glow: 0.,
            grown,
            big: true,
            whole,
        };
        let marks = [
            mark(0, 0., 10., 0.1, false),
            mark(0, 10., 20., 0.2, false),
            mark(1, 25., 45., 0.2, true),
            mark(1, 45., 65., 0.1, true),
            mark(2, 70., 85., 0.15, true),
            mark(2, 85., 100., 0.25, true),
            mark(2, 100., 120., 0.05, true),
        ];
        let texts = ["O", "h ", "حبي", "بي", "तु", "म", "से"].map(gpui::SharedString::from);
        let pieces = word_pieces(&marks, &texts);

        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces[0].1, "O");
        assert_eq!(pieces[1].1, "h ");
        assert_eq!(pieces[2].1, "حبيبي");
        assert_eq!((pieces[2].0.start, pieces[2].0.end), (px(25.), px(65.)));
        assert_eq!(pieces[2].0.grown, 0.1);
        assert_eq!(pieces[3].1, "तुमसे");
        assert_eq!((pieces[3].0.start, pieces[3].0.end), (px(70.), px(120.)));
        assert_eq!(pieces[3].0.grown, 0.05);
    }

    #[test]
    fn a_ligature_keeps_the_timing_of_its_last_fragment() {
        let ms = Duration::from_millis;
        let words = [(0, 200, "नज़्"), (1000, 2500, "में")].map(|(s, e, t)| LyricsWord {
            start: ms(s),
            end: ms(e),
            text: t.to_owned(),
        });
        let parts = karaoke_parts("नज़्में", &words);
        let windows = [0, 1].map(|w| karaoke_window(Duration::ZERO, &words, w));
        for final_glyph in [15, 18] {
            let g = [(0, 0.), (3, 10.), (12, 20.), (final_glyph, 30.)];
            let plan = wrap_ltr(&parts, &g, (40., 80.));
            let (units, moments) = spoken_units(&plan, &windows);
            assert_eq!(plan.cells[0], [(px(0.), 0, 0), (px(10.), 0, 1)]);
            assert_eq!(plan.letters[0][1], "ज़्में");
            assert_eq!(row_word_spans(&plan, &|f| units[f]), [(0, 1)]);
            assert_eq!(moments, [(Duration::ZERO, ms(200)), (secs(1), ms(2500))]);
        }
    }

    #[test]
    fn whitespace_marks_stay_separate_from_preceding_space() {
        let g = [(0, 0.), (1, 10.), (2, 20.), (2, 30.), (5, 40.)];
        let plan = wrap_ltr(&lyrics_parts("a िक", None), &g, (50., 30.));
        assert_eq!(plan.widths, [px(20.), px(30.)]);
        assert_eq!(plan.rows, [0..1, 1..2]);
        assert_eq!(plan.text, ["a ", "िक"]);
        assert_eq!((&*plan.letters[0][1], &*plan.letters[1][0]), (" ", "ि"));
        for (text, space, accents, base) in [
            ("a \u{0301}b", 13.3, &[23.4][..], 20.),
            ("a \u{0301}b", 14.449, &[13.301], 28.898),
            ("a \u{0301}\u{0302}b", 14.449, &[13.301, 14.449], 28.898),
            ("a \u{0361}b", 13.348, &[12.744], 20.016),
            ("a \u{0301}b", 10., &[], 20.),
            ("a \u{0301}b", 10., &[], 10.),
        ] {
            let parts = lyrics_parts(text, None);
            let mut glyphs = vec![(0, 0.), (1, space)];
            glyphs.extend(accents.iter().enumerate().map(|(i, &x)| (2 + 2 * i, x)));
            glyphs.push((text.len() - 1, base));
            let (line, zero, base_px) = (base + 14., px(0.), px(base));
            let wrapped = wrap_ltr(&parts, &glyphs, (line, base));
            let cells = [(zero, 0, 0), (px(space), 0, 0), (base_px, 1, 1)];
            assert_eq!(wrapped.widths, [base_px, px(line) - base_px]);
            assert_eq!(wrapped.text, ["a ", &text[2..]]);
            assert_eq!(wrapped.cells, [cells[..2].to_vec(), vec![(zero, 1, 1)]]);
            let full = wrap_ltr(&parts, &glyphs, (line, line));
            assert_eq!(full.cells[0], cells);
            assert_eq!(row_word_spans(&full, &|u| u), [(0, 0), (1, 1)]);
        }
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
        let words =
            [(1500, 1900, "first"), (2000, 2400, "second")].map(|(start, end, text)| LyricsWord {
                start: Duration::from_millis(start),
                end: Duration::from_millis(end),
                text: text.to_owned(),
            });

        assert_eq!(
            karaoke_window(Duration::from_millis(1000), &words, 0),
            (Duration::from_millis(1000), Duration::from_millis(1900))
        );
    }

    #[test]
    fn an_overlapped_primary_line_keeps_singing_in_the_background() {
        let line = worded(2, 8, 8, "Wake me up inside");

        for (at, visible) in [
            (Duration::from_millis(1999), false),
            (secs(5), true),
            (secs(8), true),
            (secs(8) + karaoke_tail(), false),
        ] {
            assert_eq!(primary_karaoke_visible(&line, false, at), visible, "{at:?}");
        }
    }

    #[test]
    fn the_active_primary_line_keeps_its_completed_sweep_until_departure() {
        let line = worded(2, 5, 5, "line");

        assert!(primary_karaoke_visible(&line, true, secs(8)));
    }

    #[test]
    fn a_finished_background_line_fades_from_white_to_gray() {
        let line = worded(2, 8, 8, "Wake me up inside");
        let fade = Motion::Control.span();

        for (active, at, faded) in [
            (false, Duration::from_millis(7999), 0.),
            (false, secs(8) + fade / 2, 0.5),
            (false, secs(8) + fade, 1.),
            (true, secs(8) + fade, 0.),
        ] {
            assert_eq!(primary_karaoke_fade(&line, active, at), faded, "{at:?}");
        }
    }

    #[test]
    fn only_a_currently_singing_background_line_gets_the_reduced_blur() {
        let line = worded(2, 8, 8, "Wake me up inside");

        for (active, at, singing) in [
            (false, Duration::from_millis(1999), false),
            (false, secs(5), true),
            (false, secs(8), false),
            (true, secs(5), false),
        ] {
            assert_eq!(
                background_line_singing(&line, active, at),
                singing,
                "{at:?}"
            );
        }
    }

    #[test]
    fn a_finished_line_stays_past_during_a_gap() {
        assert!(line_has_passed(&line(2, 5, "line"), secs(8)));
    }
}
