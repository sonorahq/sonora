//! Lyrics as every source and the app read them: LRC and TTML sheets parsed into lines, shaped
//! and romanised, and the hits of every source ranked against the track that is playing. The
//! sources that serve nothing but lyrics live in `lyric-sources`, and a provider with lyrics of
//! its own fetches them in its own crate.

pub mod catalog;
mod japanese;
pub mod lrc;
pub mod romanize;
mod shape;
pub mod sheet;
pub mod ttml;

use std::collections::HashSet;
use std::time::Duration;

use music::{Isrc, Lyrics, LyricsHit, LyricsLine, LyricsQuery, LyricsWord};

/// The latest a line or word may start. Anyone can publish a sheet, and a stamp near the end of
/// what a `Duration` holds overflows wherever it is drawn.
pub const LAST_STAMP: Duration = Duration::from_secs(24 * 60 * 60);

/// A stamp given in milliseconds, or `None` for one no song reaches.
pub fn stamp(millis: u64) -> Option<Duration> {
    Some(Duration::from_millis(millis)).filter(|at| *at <= LAST_STAMP)
}

/// The most bytes a sheet may take. The longest songs with a stamp on every syllable stay well under
/// it, and what a parser makes of a sheet grows to many times its size.
pub const LARGEST_SHEET: usize = 512 * 1024;

/// The start of `text` that fits in [`LARGEST_SHEET`].
pub fn fitting(text: &str) -> &str {
    &text[..text.floor_char_boundary(LARGEST_SHEET)]
}

/// The most lines a sheet keeps, several times what the longest songs have.
const MOST_LINES: usize = 3_000;
/// The most bytes of one line, enough for a verse written without a break.
const LONGEST_LINE: usize = 4_096;
/// The most bytes of a line timed word by word. A phone draws every letter of such a line as a piece of
/// its own.
const LONGEST_TIMED: usize = 1_500;
/// The most voices beside the lead of one line.
const MOST_LANES: usize = 8;

/// Cuts a sheet to what a song can have, since every line of it is measured before the first one is
/// drawn. A line too long to time loses the times of its words.
fn fit(lyrics: &mut Lyrics) {
    match lyrics {
        Lyrics::Plain { text, .. } => {
            let fits = |text: &str| {
                text.lines().count() <= MOST_LINES
                    && text.lines().all(|line| line.len() <= LONGEST_LINE)
            };
            if !fits(text) {
                *text = text
                    .lines()
                    .take(MOST_LINES)
                    .map(|line| &line[..line.floor_char_boundary(LONGEST_LINE)])
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
        Lyrics::Synced { lines } => {
            let short = |text: &str, words: &Option<Vec<LyricsWord>>| match words {
                Some(_) => text.len() <= LONGEST_TIMED,
                None => text.len() <= LONGEST_LINE,
            };
            let fits = |line: &LyricsLine| {
                short(&line.text, &line.words)
                    && line.secondary.len() <= MOST_LANES
                    && line
                        .secondary
                        .iter()
                        .all(|lane| short(&lane.text, &lane.words))
            };
            if lines.len() <= MOST_LINES && lines.iter().all(fits) {
                return;
            }
            let cut = |text: &mut String, words: &mut Option<Vec<LyricsWord>>| {
                if !short(text, words) {
                    text.truncate(text.floor_char_boundary(LONGEST_LINE));
                    *words = None;
                }
            };
            *lines = lines
                .iter()
                .take(MOST_LINES)
                .cloned()
                .map(|mut line| {
                    cut(&mut line.text, &mut line.words);
                    line.secondary.truncate(MOST_LANES);
                    for lane in &mut line.secondary {
                        cut(&mut lane.text, &mut lane.words);
                    }
                    line
                })
                .collect::<Vec<_>>()
                .into();
        }
    }
}

/// The provider that reads a local file's own tags.
pub const LOCAL: &str = "Local";

/// Plain unsynced lyrics without an LRC header left in the text. [`romanize::Romanizer`] adds
/// the romanization once the sheet is shown. Text past [`LARGEST_SHEET`] is left out.
pub fn plain(text: impl Into<String>) -> Lyrics {
    Lyrics::Plain {
        text: lrc::untagged(fitting(&text.into())),
        romanized: None,
    }
}

/// `sheet` as plain lyrics, its timing and romanization dropped, for a song whose place in time
/// is unknown. Plain lyrics stay as they are.
pub fn unsynced(sheet: &Lyrics) -> Lyrics {
    match sheet {
        Lyrics::Plain { .. } => sheet.clone(),
        Lyrics::Synced { .. } => plain(sheet.text()),
    }
}

const CLOSE_ENOUGH: u64 = 3;
const WAY_OFF: u64 = 10;
const TITLE: u32 = 40;
const ARTIST: u32 = 30;
const ALBUM: u32 = 15;
const SYNCED: u32 = 200;
const WORDED: u32 = 400;
const DRIFTED: u32 = 50;
const TRUNCATED: u32 = 500;
const TRUSTED: u32 = 25;
/// The grade of a full synced sheet, and of one timed word by word when those rank apart.
const SYNCED_GRADE: u8 = 2;
const WORDED_GRADE: u8 = 3;
/// The selectors that ask for text or emoji presentation of a symbol, so `♥` and `♥️` compare
/// equal.
const VARIATION_SELECTORS: [char; 2] = ['\u{fe0e}', '\u{fe0f}'];

/// The service a source's sheets come through, which has to be named with a link back wherever
/// they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LyricsCredit {
    pub name: &'static str,
    pub url: &'static str,
}

/// The key lrc.red is stored under in the lyrics source settings, kept from when it was named
/// after the Apple Music sheets it serves.
pub const LRC_RED: &str = "Apple Music";
/// lrc.red's terms ask every app that shows its sheets to credit it with a link back.
const LRC_RED_CREDIT: LyricsCredit = LyricsCredit {
    name: "lrc.red",
    url: "https://lrc.red",
};

/// The community lyrics database of Better Lyrics.
pub const UNISON: &str = "Unison";
/// Unison's license asks every app to credit it with a link back, and each sheet also names its
/// own page and submitter through `LyricsHit::attribution`.
const UNISON_CREDIT: LyricsCredit = LyricsCredit {
    name: "Unison",
    url: "https://unison.betterlyrics.org",
};

/// The credit a sheet from `source` has to carry, or `None` when its source asks for none.
pub fn credit(source: &str) -> Option<LyricsCredit> {
    match source {
        LRC_RED => Some(LRC_RED_CREDIT),
        UNISON => Some(UNISON_CREDIT),
        _ => None,
    }
}

pub fn rank(query: &LyricsQuery, hits: Vec<LyricsHit>) -> Vec<LyricsHit> {
    rank_with_priority(query, hits, &[], false)
}

/// Ranks hits best first and removes duplicates. Synced lyrics beat plain ones, which beat
/// cut-short ones, and with `worded_first` lyrics timed word by word beat every other kind.
/// Within one of those kinds the source earlier in `priority` wins, and the match score, which
/// favours word-by-word timing, settles the rest. Sources missing from `priority` come after
/// the rest.
pub fn rank_with_priority(
    query: &LyricsQuery,
    hits: Vec<LyricsHit>,
    priority: &[String],
    worded_first: bool,
) -> Vec<LyricsHit> {
    let position = |source: &str| {
        priority
            .iter()
            .position(|name| name == source)
            .unwrap_or(priority.len())
    };
    let mut scored: Vec<(u8, usize, i64, LyricsHit)> = hits
        .into_iter()
        .filter(|hit| eligible(query, hit))
        .map(|mut hit| {
            fit(&mut hit.lyrics);
            (
                grade(query, &hit.lyrics, worded_first),
                position(hit.source),
                score(query, &hit),
                hit,
            )
        })
        .collect();
    scored.sort_by(
        |(left_grade, left_place, left_score, left),
         (right_grade, right_place, right_score, right)| {
            right_grade
                .cmp(left_grade)
                .then_with(|| left_place.cmp(right_place))
                .then_with(|| right_score.cmp(left_score))
                .then_with(|| left.source.cmp(right.source))
                .then_with(|| left.title.cmp(&right.title))
        },
    );

    let mut seen = HashSet::new();
    scored
        .into_iter()
        .map(|(_, _, _, hit)| hit)
        .filter(|hit| seen.insert(fingerprint(&hit.lyrics)))
        .collect()
}

pub fn reshape(hits: &mut [LyricsHit]) {
    let Some(guide) = hits
        .iter()
        .find(|hit| hit.lyrics.synced() && !hit.lyrics.worded())
        .map(|hit| hit.lyrics.clone())
    else {
        return;
    };
    for hit in hits
        .iter_mut()
        .filter(|hit| hit.lyrics.worded() && hit.trust < TRUSTED && !layered(&hit.lyrics))
    {
        if let Some(conformed) = shape::conform(&hit.lyrics, &guide) {
            hit.lyrics = conformed;
            fit(&mut hit.lyrics);
        }
    }
}

fn layered(lyrics: &Lyrics) -> bool {
    let Lyrics::Synced { lines } = lyrics else {
        return false;
    };
    lines
        .iter()
        .any(|line| !line.secondary.is_empty() || !line.voice.lead())
}

pub fn eligible(query: &LyricsQuery, hit: &LyricsHit) -> bool {
    matched(query, hit) && !hit.lyrics.is_empty() && !low_quality(&hit.lyrics)
}

pub fn instrumental(query: &LyricsQuery, hits: &[LyricsHit]) -> bool {
    let matching = || hits.iter().filter(|hit| matched(query, hit));
    matching().any(|hit| hit.instrumental) && !matching().any(|hit| !hit.lyrics.is_empty())
}

/// Whether a hit is for the queried track at all: the same recording by its ISRC, or the same
/// title and artist, and a length close enough when both are known. Ranking and the instrumental
/// check never look at any other hit.
pub fn matched(query: &LyricsQuery, hit: &LyricsHit) -> bool {
    same_recording(query, hit.isrc.as_ref(), hit.duration)
        || matches(query, &hit.title, &hit.artist, hit.duration)
}

/// Whether a song a source lists under `isrc` is the queried recording, whatever it is called
/// there. A length that is way off means the query carries a wrong code, so the names have to
/// match instead.
pub fn same_recording(
    query: &LyricsQuery,
    isrc: Option<&Isrc>,
    duration: Option<Duration>,
) -> bool {
    query.isrc.is_some() && query.isrc.as_ref() == isrc && lasts_alike(query, duration)
}

/// [`matched`] for a song a source lists before handing over its lyrics, so a source can skip
/// downloading sheets that would be dropped anyway.
pub fn matches(query: &LyricsQuery, title: &str, artist: &str, duration: Option<Duration>) -> bool {
    alike(title, &query.title)
        && artists_alike(artist, &query.artist)
        && lasts_alike(query, duration)
}

/// Whether a length is close enough to the queried one, which an unknown one always is.
fn lasts_alike(query: &LyricsQuery, duration: Option<Duration>) -> bool {
    duration.is_none_or(|duration| {
        query.duration.is_zero() || duration.as_secs().abs_diff(query.duration.as_secs()) <= WAY_OFF
    })
}

pub fn score(query: &LyricsQuery, hit: &LyricsHit) -> i64 {
    let mut score: i64 = i64::from(hit.trust);
    if let Some(duration) = hit.duration {
        let drift = duration.as_secs().abs_diff(query.duration.as_secs());
        if drift <= CLOSE_ENOUGH {
            score += i64::from(100 - (drift as u32) * 10);
        } else if drift > WAY_OFF {
            score -= i64::from(DRIFTED);
        }
    }
    let recorded = same_recording(query, hit.isrc.as_ref(), hit.duration);
    if recorded || alike(&hit.title, &query.title) {
        score += i64::from(TITLE);
    }
    if recorded || artists_alike(&hit.artist, &query.artist) {
        score += i64::from(ARTIST);
    }
    if let Some(album) = &query.album
        && let Some(named) = &hit.album
        && alike(named, album)
    {
        score += i64::from(ALBUM);
    }
    if hit.lyrics.synced() {
        score += i64::from(SYNCED);
    }
    if hit.lyrics.worded() {
        score += i64::from(WORDED);
    }
    if truncated(&hit.lyrics, query.duration) {
        score -= i64::from(TRUNCATED);
    }
    score
}

/// Whether a sheet is the best kind a source can offer: synced and running the length of the
/// track, and with `worded_first` timed word by word too. Once the preferred source has one, no
/// later answer outranks it.
pub fn best_kind(query: &LyricsQuery, lyrics: &Lyrics, worded_first: bool) -> bool {
    let best = match worded_first {
        true => WORDED_GRADE,
        false => SYNCED_GRADE,
    };
    grade(query, lyrics, worded_first) == best
}

/// What kind of lyrics a sheet is, for ranking: plain below synced, and with `worded_first`
/// synced below timed word by word. A sheet that ends well before the track does counts as the
/// lowest kind whatever its timing.
fn grade(query: &LyricsQuery, lyrics: &Lyrics, worded_first: bool) -> u8 {
    if truncated(lyrics, query.duration) {
        return 0;
    }
    match (lyrics.synced(), worded_first && lyrics.worded()) {
        (_, true) => WORDED_GRADE,
        (true, false) => SYNCED_GRADE,
        (false, false) => 1,
    }
}

fn truncated(lyrics: &Lyrics, duration: Duration) -> bool {
    let Some(span) = lyrics.span() else {
        return false;
    };
    !duration.is_zero() && span.as_secs_f64() < duration.as_secs_f64() * 0.6
}

fn low_quality(lyrics: &Lyrics) -> bool {
    let Lyrics::Synced { lines } = lyrics else {
        return false;
    };
    let texts = lines.iter().flat_map(|line| {
        std::iter::once(line.text.as_str()).chain(
            line.secondary
                .iter()
                .map(|secondary| secondary.text.as_str()),
        )
    });
    let (total, noisy) = texts.fold((0usize, 0usize), |(total, noisy), text| {
        (total + 1, noisy + usize::from(stretched_shout(text)))
    });
    noisy >= 3 && noisy.saturating_mul(6) >= total
}

fn stretched_shout(text: &str) -> bool {
    let mut uppercase = false;
    let mut lowercase = false;
    let mut previous = None;
    let mut run = 0usize;
    let mut longest = 0usize;
    for letter in text.chars().filter(|letter| letter.is_alphabetic()) {
        uppercase |= letter.is_uppercase();
        lowercase |= letter.is_lowercase();
        let folded = letter.to_lowercase().next().unwrap_or(letter);
        if previous == Some(folded) {
            run += 1;
        } else {
            previous = Some(folded);
            run = 1;
        }
        longest = longest.max(run);
    }
    uppercase && !lowercase && longest >= 3
}

/// What two sheets share when they are the same lyrics: their letters and digits, lowercased,
/// behind what kind of sheet they are. It is written into one buffer sized for the whole sheet.
fn fingerprint(lyrics: &Lyrics) -> String {
    let trim = |print: &mut String, text: &str| {
        print.extend(
            text.chars()
                .filter(|letter| letter.is_alphanumeric())
                .flat_map(char::to_lowercase),
        );
    };
    match lyrics {
        Lyrics::Plain { text, .. } => {
            let mut print = String::with_capacity(text.len() + 6);
            print.push_str("plain:");
            trim(&mut print, text);
            print
        }
        Lyrics::Synced { lines } => {
            let worded = lines.iter().any(LyricsLine::worded);
            let texts = || {
                lines.iter().flat_map(|line| {
                    std::iter::once(line.text.as_str()).chain(
                        line.secondary
                            .iter()
                            .map(|secondary| secondary.text.as_str()),
                    )
                })
            };
            let mut print = String::with_capacity(texts().map(str::len).sum::<usize>() + 13);
            print.push_str(match worded {
                true => "synced:true:",
                false => "synced:false:",
            });
            for text in texts() {
                trim(&mut print, text);
            }
            print
        }
    }
}

fn alike(left: &str, right: &str) -> bool {
    let (left, right) = (undecorated(left), undecorated(right));
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left == right {
        return true;
    }
    let (short, long) = match left.len() <= right.len() {
        true => (&left, &right),
        false => (&right, &left),
    };
    long.contains(short.as_str()) && short.len() * 2 >= long.len()
}

fn artists_alike(left: &str, right: &str) -> bool {
    alike(left, right)
        || artist_names(left).any(|left| artist_names(right).any(|right| alike(left, right)))
}

fn artist_names(artists: &str) -> impl Iterator<Item = &str> {
    artists
        .split([',', '&', ';'])
        .map(str::trim)
        .filter(|artist| !artist.is_empty())
}

/// A title or name folded for comparison: the lowercase letters and digits outside brackets and
/// before any ` - ` suffix. A name wholly in brackets, such as `(Interlude)`, keeps the outermost
/// text they hold, and one with no letter or digit, such as `☆♥`, keeps its other visible
/// characters instead, so each still matches itself.
pub(crate) fn undecorated(text: &str) -> String {
    let text = text.split(" - ").next().unwrap_or(text);
    let mut depth = 0usize;
    let nested: Vec<(usize, char)> = text
        .chars()
        .filter_map(|letter| match letter {
            '(' | '[' => {
                depth += 1;
                None
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                None
            }
            _ => Some((depth, letter)),
        })
        .collect();
    let shallowest = nested
        .iter()
        .filter(|(_, letter)| !letter.is_whitespace() && !VARIATION_SELECTORS.contains(letter))
        .map(|&(depth, _)| depth)
        .min()
        .unwrap_or(0);
    let bare: Vec<char> = nested
        .into_iter()
        .filter(|&(depth, _)| depth == shallowest)
        .map(|(_, letter)| letter)
        .collect();
    let letters: String = bare
        .iter()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(|letter| letter.to_lowercase())
        .collect();
    if !letters.is_empty() {
        return letters;
    }
    bare.into_iter()
        .filter(|symbol| !symbol.is_whitespace() && !VARIATION_SELECTORS.contains(symbol))
        .collect()
}

pub fn active(lines: &[LyricsLine], at: Duration) -> Option<usize> {
    lines.iter().rposition(|line| line.start <= at)
}

pub fn active_word(words: &[LyricsWord], at: Duration) -> Option<usize> {
    words
        .iter()
        .rposition(|word| word.start <= at)
        .filter(|index| at < words[*index].end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::{Lyrics, Voice};

    fn hit(title: &str, artist: &str, seconds: u64, synced: bool) -> LyricsHit {
        LyricsHit {
            source: "test",
            trust: 0,
            lyrics: match synced {
                true => Lyrics::Synced {
                    lines: vec![line(0, seconds.saturating_sub(2), title)].into(),
                },
                false => crate::plain(format!("la {title}")),
            },
            instrumental: false,
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: None,
            duration: Some(Duration::from_secs(seconds)),
            isrc: None,
            writers: Vec::new(),
            attribution: None,
        }
    }

    fn line(start: u64, end: u64, text: &str) -> LyricsLine {
        LyricsLine {
            start: Duration::from_secs(start),
            end: Some(Duration::from_secs(end)),
            text: text.to_owned(),
            romanized: None,
            words: None,
            secondary: Vec::new(),
            voice: Voice::Lead,
        }
    }

    fn query() -> LyricsQuery {
        LyricsQuery {
            title: "Jaded".to_owned(),
            artist: "Spiritbox".to_owned(),
            album: None,
            duration: Duration::from_secs(263),
            isrc: None,
            track: None,
        }
    }

    #[test]
    fn a_hit_for_the_recording_counts_whatever_the_song_is_called() {
        let coded = LyricsQuery {
            isrc: Isrc::read("USRC12100001"),
            ..query()
        };
        let renamed = |isrc: &str, seconds| LyricsHit {
            isrc: Isrc::read(isrc),
            ..hit("Hastıyım", "Someone Else", seconds, true)
        };
        assert!(matched(&coded, &renamed("USRC12100001", 263)));
        assert!(!matched(&coded, &renamed("USRC12100002", 263)));
        assert!(!matched(&query(), &renamed("USRC12100001", 263)));
        // a length that is way off means the track carries a wrong code
        assert!(!matched(&coded, &renamed("USRC12100001", 180)));
        // another release of the song keeps matching by name
        let reissue = LyricsHit {
            isrc: Isrc::read("USRC12100002"),
            ..hit("Jaded", "Spiritbox", 263, true)
        };
        assert!(matched(&coded, &reissue));
    }

    #[test]
    fn the_closest_duration_wins() {
        let hits = vec![
            hit("Jaded", "Spiritbox", 200, true),
            hit("Jaded", "Spiritbox", 263, false),
        ];
        let ranked = rank(&query(), hits);
        assert_eq!(ranked[0].duration, Some(Duration::from_secs(263)));
    }

    #[test]
    fn synced_breaks_a_tie() {
        let hits = vec![
            hit("Jaded", "Spiritbox", 263, false),
            hit("Jaded", "Spiritbox", 263, true),
        ];
        let ranked = rank(&query(), hits);
        assert!(ranked[0].lyrics.synced());
    }

    #[test]
    fn a_wrong_track_falls_behind() {
        let hits = vec![
            hit("Something Else", "Nobody", 263, true),
            hit("Jaded", "Spiritbox", 261, false),
        ];
        let ranked = rank(&query(), hits);
        assert_eq!(ranked[0].title, "Jaded");
        assert_eq!(ranked.len(), 1);
    }

    #[test]
    fn karaoke_cannot_rescue_the_wrong_artist() {
        let mut wrong = hit("Jaded", "Aerosmith", 263, true);
        let Lyrics::Synced { lines } = &wrong.lyrics else {
            unreachable!()
        };
        let mut lines = lines.to_vec();
        lines[0].words = Some(vec![LyricsWord {
            start: Duration::ZERO,
            end: Duration::from_secs(1),
            text: "wrong song".to_owned(),
        }]);
        wrong.lyrics = Lyrics::Synced {
            lines: lines.into(),
        };

        let ranked = rank(&query(), vec![wrong, hit("Jaded", "Spiritbox", 263, false)]);

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].artist, "Spiritbox");
    }

    #[test]
    fn noisy_karaoke_cannot_beat_clean_lyrics() {
        let mut noisy = hit("In Waves", "Trivium", 302, true);
        let mut lines: Vec<LyricsLine> = (0..12)
            .map(|index| line(index, index + 1, "Pulling everyone down with me"))
            .collect();
        for text in ["IN WAVESSSSS!", "PERPETUALLYYY!!!", "AHHHHHHH!!!!!"] {
            let mut shouted = line(lines.len() as u64, lines.len() as u64 + 1, text);
            shouted.words = Some(vec![LyricsWord {
                start: shouted.start,
                end: shouted.end.expect("the test line has an end"),
                text: text.to_owned(),
            }]);
            lines.push(shouted);
        }
        noisy.lyrics = Lyrics::Synced {
            lines: lines.into(),
        };

        let query = LyricsQuery {
            title: "In Waves".to_owned(),
            artist: "Trivium".to_owned(),
            album: Some("In Waves".to_owned()),
            duration: Duration::from_secs(302),
            isrc: None,
            track: None,
        };
        let ranked = rank(&query, vec![noisy, hit("In Waves", "Trivium", 302, true)]);

        assert_eq!(ranked.len(), 1);
        assert!(!low_quality(&ranked[0].lyrics));
    }

    #[test]
    fn one_stylized_shout_does_not_reject_an_otherwise_clean_sheet() {
        let mut lines: Vec<LyricsLine> = (0..12)
            .map(|index| line(index, index + 1, "ordinary line"))
            .collect();
        lines.push(line(12, 13, "NOOO!!!"));

        assert!(!low_quality(&Lyrics::Synced {
            lines: lines.into()
        }));
    }

    #[test]
    fn a_title_wholly_in_brackets_matches_itself() {
        for (title, found, matches) in [
            ("(Interlude)", "[Interlude]", true),
            ("(Interlude)", "(Outro)", false),
            ("((Interlude)\u{fe0f})", "Interlude", true),
            ("(Interlude (Acoustic))", "Interlude (Acoustic)", true),
            ("(Interlude - Acoustic)", "Interlude - Acoustic", true),
            (
                "(Interlude (Acoustic))",
                "(Interlude (Acoustic)) - Single",
                true,
            ),
        ] {
            assert_eq!(alike(title, found), matches, "{title} against {found}");
        }
    }

    #[test]
    fn a_title_of_symbols_alone_matches_itself() {
        let query = LyricsQuery {
            title: "☆♥".to_owned(),
            ..query()
        };

        let ranked = rank(
            &query,
            vec![
                hit("😂", "Spiritbox", 263, true),
                hit("☆ ♥\u{fe0f}", "Spiritbox", 263, false),
            ],
        );

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].title, "☆ ♥\u{fe0f}");
    }

    #[test]
    fn a_same_length_song_by_the_same_artist_is_still_rejected() {
        let query = LyricsQuery {
            title: "Versailles".to_owned(),
            artist: "Pinback".to_owned(),
            album: Some("Nautical Antiques".to_owned()),
            duration: Duration::from_secs(213),
            isrc: None,
            track: None,
        };

        let ranked = rank(
            &query,
            vec![
                hit("Loro", "Pinback", 214, true),
                hit("Versailles", "Pinback", 213, false),
            ],
        );

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].title, "Versailles");
    }

    #[test]
    fn a_different_recording_is_not_treated_as_the_same_track() {
        let ranked = rank(
            &query(),
            vec![
                hit("Jaded", "Spiritbox", 220, true),
                hit("Jaded", "Spiritbox", 263, false),
            ],
        );

        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].duration, Some(Duration::from_secs(263)));
    }

    #[test]
    fn one_shared_artist_is_enough_for_a_collaboration() {
        let mut query = query();
        query.artist = "Spiritbox, Megan Thee Stallion".to_owned();

        let ranked = rank(&query, vec![hit("Jaded", "Spiritbox", 263, false)]);

        assert_eq!(ranked.len(), 1);
    }

    #[test]
    fn worded_beats_merely_synced() {
        let mut worded = hit("Jaded", "Spiritbox", 263, true);
        let Lyrics::Synced { lines } = &worded.lyrics else {
            unreachable!()
        };
        let mut lines = lines.to_vec();
        lines[0].text = "another take".to_owned();
        lines[0].words = Some(vec![LyricsWord {
            start: Duration::ZERO,
            end: Duration::from_secs(1),
            text: "another take".to_owned(),
        }]);
        worded.lyrics = Lyrics::Synced {
            lines: lines.into(),
        };

        let ranked = rank(&query(), vec![hit("Jaded", "Spiritbox", 263, true), worded]);
        assert!(ranked[0].lyrics.worded());
    }

    #[test]
    fn a_matching_album_pulls_ahead() {
        let mut named = hit("Jaded", "Spiritbox", 263, true);
        named.album = Some("Eternal Blue".to_owned());
        let mut plain = hit("Jaded", "Spiritbox", 263, true);
        plain.lyrics = Lyrics::Synced {
            lines: vec![line(0, 261, "a different upload")].into(),
        };

        let mut query = query();
        query.album = Some("Eternal Blue".to_owned());
        let ranked = rank(&query, vec![plain, named]);
        assert_eq!(ranked[0].album.as_deref(), Some("Eternal Blue"));
    }

    #[test]
    fn a_truncated_sync_falls_behind() {
        let mut cut = hit("Jaded", "Spiritbox", 263, true);
        cut.lyrics = Lyrics::Synced {
            lines: vec![line(0, 40, "stops far too early")].into(),
        };

        let ranked = rank(&query(), vec![cut, hit("Jaded", "Spiritbox", 263, true)]);
        assert!(ranked[0].lyrics.span() > Some(Duration::from_secs(200)));
    }

    #[test]
    fn equal_hits_keep_a_stable_order() {
        let mut left = hit("Jaded", "Spiritbox", 263, true);
        left.source = "Beta";
        let mut right = left.clone();
        right.source = "Alpha";
        right.lyrics = Lyrics::Synced {
            lines: vec![line(0, 261, "a different upload")].into(),
        };

        let ranked = rank(&query(), vec![left.clone(), right.clone()]);
        let reversed = rank(&query(), vec![right, left]);
        assert_eq!(ranked[0].source, "Alpha");
        assert_eq!(reversed[0].source, "Alpha");
    }

    #[test]
    fn twin_uploads_collapse_into_one() {
        let hits = vec![
            hit("Jaded", "Spiritbox", 263, true),
            hit("Jaded", "Spiritbox", 263, true),
        ];
        assert_eq!(rank(&query(), hits).len(), 1);
    }

    #[test]
    fn trust_settles_an_otherwise_even_match() {
        let mut direct = hit("Jaded", "Spiritbox", 263, true);
        direct.trust = 25;
        direct.lyrics = Lyrics::Synced {
            lines: vec![line(0, 261, "a different upload")].into(),
        };
        direct.source = "Direct";

        let ranked = rank(&query(), vec![hit("Jaded", "Spiritbox", 263, true), direct]);
        assert_eq!(ranked[0].source, "Direct");
    }

    #[test]
    fn a_short_title_does_not_match_a_long_one() {
        assert!(alike("Don't Stop", "dont stop"));
        assert!(alike("Jaded", "JADED"));
        assert!(!alike("Jaded", "Rotoscope"));
        assert!(!alike("Love", "Love Story (Taylor's Version)"));
        assert!(alike("Jaded", "Jaded - Single"));
        assert!(alike("Jaded (Remastered 2024)", "Jaded"));
        assert!(alike("Love Story", "Love Story (Taylor's Version)"));
    }

    #[test]
    fn the_active_line_follows_the_clock() {
        let lines = vec![line(0, 5, "one"), line(5, 9, "two")];
        assert_eq!(active(&lines, Duration::from_secs(2)), Some(0));
        assert_eq!(active(&lines, Duration::from_secs(6)), Some(1));
        assert_eq!(active(&lines, Duration::from_secs(30)), Some(1));
    }

    #[test]
    fn a_sung_line_holds_until_the_next_one_starts() {
        let mut padded = line(0, 12, "one");
        padded.words = Some(vec![LyricsWord {
            start: Duration::ZERO,
            end: Duration::from_secs(5),
            text: "one".to_owned(),
        }]);

        assert_eq!(
            active(std::slice::from_ref(&padded), Duration::from_secs(4)),
            Some(0)
        );
        assert_eq!(
            active(std::slice::from_ref(&padded), Duration::from_secs(8)),
            Some(0)
        );

        let pair = vec![padded, line(10, 14, "two")];
        assert_eq!(active(&pair, Duration::from_secs(8)), Some(0));
        assert_eq!(active(&pair, Duration::from_secs(10)), Some(1));
    }

    #[test]
    fn the_active_word_follows_the_clock() {
        let words = vec![
            LyricsWord {
                start: Duration::from_millis(0),
                end: Duration::from_millis(400),
                text: "one ".to_owned(),
            },
            LyricsWord {
                start: Duration::from_millis(400),
                end: Duration::from_millis(900),
                text: "two".to_owned(),
            },
        ];
        assert_eq!(active_word(&words, Duration::from_millis(100)), Some(0));
        assert_eq!(active_word(&words, Duration::from_millis(500)), Some(1));
        assert_eq!(active_word(&words, Duration::from_millis(2000)), None);
    }

    /// Every line is measured before the first is drawn, and some take minutes.
    #[test]
    fn a_sheet_keeps_what_a_song_can_have() {
        let long = "e\u{301}".repeat(100_000);
        let mut plain = Lyrics::Plain {
            text: format!("{long}\n{}", "la\n".repeat(100_000)),
            romanized: None,
        };
        fit(&mut plain);
        let text = plain.text();
        assert_eq!(text.lines().count(), MOST_LINES);
        assert!(text.lines().all(|line| line.len() <= LONGEST_LINE));

        let mut synced = Lyrics::Synced {
            lines: std::iter::once(line(0, 1, &long))
                .chain((0..10_000).map(|_| line(0, 1, "la")))
                .collect::<Vec<_>>()
                .into(),
        };
        fit(&mut synced);
        let Lyrics::Synced { lines } = synced else {
            panic!("still synced");
        };
        assert_eq!(lines.len(), MOST_LINES);
        assert!(lines.iter().all(|line| line.text.len() <= LONGEST_LINE));
    }
}
