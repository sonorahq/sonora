use std::collections::HashMap;
use std::time::Duration;

use deunicode::deunicode_char;
use pinyin::ToPinyin as _;
use unicode_normalization::char::is_combining_mark;

use music::{Lyrics, LyricsHit, LyricsLine, LyricsWord, RomanizedText, WritingSystem};

use super::japanese::Readings;

/// The writing systems whose lyrics are given a romanization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scripts(u8);

impl Scripts {
    /// Every writing system.
    pub const ALL: Self = Self((1 << WritingSystem::ALL.len()) - 1);
    /// No writing system, for a listener who reads no romanization.
    pub const NONE: Self = Self(0);

    pub fn contains(self, system: WritingSystem) -> bool {
        self.0 & bit(system) != 0
    }

    /// Whether every writing system of `other` is in this set too.
    pub fn covers(self, other: Self) -> bool {
        other.0 & !self.0 == 0
    }
}

impl FromIterator<WritingSystem> for Scripts {
    fn from_iter<I: IntoIterator<Item = WritingSystem>>(systems: I) -> Self {
        Self(systems.into_iter().fold(0, |set, system| set | bit(system)))
    }
}

/// Romanizes lyrics in the selected scripts. Reuse one instance across a track's sheets to
/// share readings of repeated lines.
pub struct Romanizer {
    scripts: Scripts,
    /// The romanization of every line converted so far, by writing system.
    lines: [HashMap<String, Option<RomanizedText>>; WritingSystem::ALL.len()],
    readings: Readings,
}

impl Romanizer {
    pub fn new(scripts: Scripts) -> Self {
        Self {
            scripts,
            lines: Default::default(),
            readings: Readings::default(),
        }
    }

    /// Romanizes the sheet of every hit, as [`Self::sheet`] does.
    pub fn hits(&mut self, hits: &mut [LyricsHit]) {
        for hit in hits {
            self.sheet(&mut hit.lyrics);
        }
    }

    /// Romanizes an unconverted sheet when its writing system is enabled. Detects the script
    /// from the whole sheet so kanji-only lines in a Japanese song use Japanese readings.
    pub fn sheet(&mut self, lyrics: &mut Lyrics) {
        match lyrics {
            Lyrics::Plain {
                text, romanized, ..
            } => {
                if romanized.is_none() {
                    *romanized = self.plain(text);
                }
            }
            Lyrics::Synced { lines } => {
                if lines.iter().any(romanized) {
                    // Existing romanizations (e.g. from older caches) may lack aligned words;
                    // populate them when the original line has word timings.
                    if lines.iter().any(needs_word_alignment) {
                        let mut fresh = lines.to_vec();
                        let mut updated = false;
                        for line in &mut fresh {
                            updated |= align_line_words(&mut line.romanized, line.words.as_deref());
                            for lane in &mut line.secondary {
                                updated |=
                                    align_line_words(&mut lane.romanized, lane.words.as_deref());
                            }
                        }
                        if updated {
                            *lines = fresh.into();
                        }
                    }
                    return;
                }
                let Some(system) = self.wanted(texts(&lines[..])) else {
                    return;
                };
                let mut fresh = lines.to_vec();
                let mut gained = false;
                for line in &mut fresh {
                    line.romanized = self.line(&line.text, system);
                    align_line_words(&mut line.romanized, line.words.as_deref());
                    gained |= line.romanized.is_some();
                    for lane in &mut line.secondary {
                        lane.romanized = self.line(&lane.text, system);
                        align_line_words(&mut lane.romanized, lane.words.as_deref());
                        gained |= lane.romanized.is_some();
                    }
                }
                // a sheet that gains nothing keeps its lines, so it still reads as unchanged
                if gained {
                    *lines = fresh.into();
                }
            }
        }
    }

    /// The romanization of unsynced lyrics, converted line by line so its text holds exactly one
    /// line for each line of `text`. A line that needs no romanization is left blank.
    fn plain(&mut self, text: &str) -> Option<RomanizedText> {
        let system = self.wanted(std::iter::once(text))?;
        let lines = text
            .lines()
            .map(|line| self.line(line, system).map(|romanized| romanized.text))
            .collect::<Vec<_>>();
        lines.iter().any(Option::is_some).then(|| RomanizedText {
            text: lines
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect::<Vec<_>>()
                .join("\n"),
            writing_system: system,
            words: None,
        })
    }

    /// The writing system of a sheet's texts, when it is one of the scripts.
    fn wanted<'a>(&self, texts: impl Iterator<Item = &'a str>) -> Option<WritingSystem> {
        detect(texts).filter(|system| self.scripts.contains(*system))
    }

    fn line(&mut self, text: &str, system: WritingSystem) -> Option<RomanizedText> {
        if !text.chars().any(non_latin_letter) {
            return None;
        }
        let held = &self.lines[system_index(system)];
        if let Some(romanized) = held.get(text) {
            return romanized.clone();
        }
        let romanized = convert(text, system, &mut self.readings);
        self.lines[system_index(system)].insert(text.to_owned(), romanized.clone());
        romanized
    }
}

fn romanized(line: &LyricsLine) -> bool {
    line.romanized.is_some() || line.secondary.iter().any(|lane| lane.romanized.is_some())
}

fn needs_word_alignment(line: &LyricsLine) -> bool {
    let line_needs = line
        .romanized
        .as_ref()
        .is_some_and(|romanized| romanized.words.is_none())
        && line.words.as_ref().is_some_and(|words| !words.is_empty());
    let lane_needs = line.secondary.iter().any(|lane| {
        lane.romanized
            .as_ref()
            .is_some_and(|romanized| romanized.words.is_none())
            && lane.words.as_ref().is_some_and(|words| !words.is_empty())
    });
    line_needs || lane_needs
}

fn align_line_words(
    romanized: &mut Option<RomanizedText>,
    source_words: Option<&[LyricsWord]>,
) -> bool {
    let (Some(romanized), Some(source_words)) = (romanized.as_mut(), source_words) else {
        return false;
    };
    if romanized.words.is_some() {
        return false;
    }
    romanized.words = align_words(&romanized.text, source_words);
    romanized.words.is_some()
}

/// Maps word-level timestamps from `source_words` onto whitespace-separated tokens of `romanized`.
/// Uses direct 1:1 mapping when token counts match, and piecewise-linear cumulative character
/// weight mapping otherwise so pauses and held notes are preserved without breaking whole-line
/// kanji readings. Returns `None` when timing data is missing or degenerate.
pub fn align_words(romanized: &str, source_words: &[LyricsWord]) -> Option<Vec<LyricsWord>> {
    let tokens: Vec<&str> = romanized.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }

    let valid: Vec<&LyricsWord> = source_words
        .iter()
        .filter(|word| !word.text.trim().is_empty())
        .collect();
    if valid.is_empty() {
        return None;
    }

    let min_start = valid.iter().map(|word| word.start).min()?;
    let max_end = valid.iter().map(|word| word.end.max(word.start)).max()?;
    if max_end <= min_start {
        return None;
    }

    if tokens.len() == valid.len() {
        return Some(
            tokens
                .into_iter()
                .zip(valid)
                .map(|(token, word)| LyricsWord {
                    start: word.start,
                    end: word.end.max(word.start),
                    text: token.to_owned(),
                })
                .collect(),
        );
    }

    let src_weights: Vec<f64> = valid
        .iter()
        .map(|word| {
            word.text
                .chars()
                .filter(|letter| !letter.is_whitespace())
                .count()
                .max(1) as f64
        })
        .collect();
    let src_total: f64 = src_weights.iter().sum();
    if src_total <= 0.0 {
        return None;
    }

    let mut segments: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(valid.len());
    let mut acc = 0.0;
    for (word, weight) in valid.iter().zip(src_weights) {
        let f0 = acc / src_total;
        acc += weight;
        let f1 = acc / src_total;
        let t0 = word.start.as_secs_f64();
        let t1 = word.end.max(word.start).as_secs_f64();
        segments.push((f0, f1, t0, t1));
    }

    let start_at = |frac: f64| -> f64 {
        let frac = frac.clamp(0.0, 1.0);
        let seg = segments
            .iter()
            .find(|&&(_, f1, _, _)| frac < f1)
            .or_else(|| segments.last())
            .copied()
            .unwrap_or((0.0, 1.0, 0.0, 0.0));
        let span = (seg.1 - seg.0).max(f64::EPSILON);
        let ratio = ((frac - seg.0) / span).clamp(0.0, 1.0);
        seg.2 + (seg.3 - seg.2) * ratio
    };

    let end_at = |frac: f64| -> f64 {
        let frac = frac.clamp(0.0, 1.0);
        let seg = segments
            .iter()
            .rfind(|&&(f0, _, _, _)| f0 < frac)
            .or_else(|| segments.first())
            .copied()
            .unwrap_or((0.0, 1.0, 0.0, 0.0));
        let span = (seg.1 - seg.0).max(f64::EPSILON);
        let ratio = ((frac - seg.0) / span).clamp(0.0, 1.0);
        seg.2 + (seg.3 - seg.2) * ratio
    };

    let rom_weights: Vec<f64> = tokens
        .iter()
        .map(|token| token.chars().count().max(1) as f64)
        .collect();
    let rom_total: f64 = rom_weights.iter().sum();

    let mut aligned = Vec::with_capacity(tokens.len());
    let mut rom_acc = 0.0;
    for (token, weight) in tokens.into_iter().zip(rom_weights) {
        let f0 = rom_acc / rom_total;
        rom_acc += weight;
        let f1 = rom_acc / rom_total;
        let t0 = start_at(f0).max(0.0);
        let t1 = end_at(f1).max(t0);
        aligned.push(LyricsWord {
            start: Duration::from_secs_f64(t0),
            end: Duration::from_secs_f64(t1),
            text: token.to_owned(),
        });
    }
    Some(aligned)
}

fn texts(lines: &[LyricsLine]) -> impl Iterator<Item = &str> {
    lines.iter().flat_map(|line| {
        std::iter::once(line.text.as_str())
            .chain(line.secondary.iter().map(|lane| lane.text.as_str()))
    })
}

/// The writing system of a song: Japanese once any kana turns up, else the script most of its
/// non-Latin letters are in.
fn detect<'a>(texts: impl Iterator<Item = &'a str>) -> Option<WritingSystem> {
    let mut counts = [0usize; WritingSystem::ALL.len()];
    for letter in texts.flat_map(str::chars) {
        if super::japanese::kana(letter) {
            return Some(WritingSystem::Japanese);
        }
        if non_latin_letter(letter) {
            counts[system_index(system_of(letter))] += 1;
        }
    }
    counts
        .into_iter()
        .enumerate()
        .filter(|(_, count)| *count > 0)
        .max_by_key(|(_, count)| *count)
        .map(|(index, _)| WritingSystem::ALL[index])
}

/// Leaves lines without non-Latin letters untouched, regardless of the song's writing system.
fn convert(text: &str, system: WritingSystem, readings: &mut Readings) -> Option<RomanizedText> {
    if !text.chars().any(non_latin_letter) {
        return None;
    }

    let romanized = match system {
        WritingSystem::Japanese => super::japanese::romanize(text, readings),
        WritingSystem::Chinese => chinese(text),
        _ => universal(text),
    };
    let romanized = tidy(&romanized);
    (!romanized.is_empty() && romanized != tidy(text)).then_some(RomanizedText {
        text: romanized,
        writing_system: system,
        words: None,
    })
}

fn system_of(letter: char) -> WritingSystem {
    match letter as u32 {
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => {
            WritingSystem::Chinese
        }
        0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7af | 0xd7b0..=0xd7ff => {
            WritingSystem::Korean
        }
        0x0400..=0x052f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => {
            WritingSystem::Cyrillic
        }
        0x0370..=0x03ff | 0x1f00..=0x1fff => WritingSystem::Greek,
        0x0600..=0x06ff | 0x0750..=0x077f | 0x08a0..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff => {
            WritingSystem::Arabic
        }
        _ => WritingSystem::Other,
    }
}

const fn bit(system: WritingSystem) -> u8 {
    1 << system_index(system)
}

const fn system_index(system: WritingSystem) -> usize {
    match system {
        WritingSystem::Japanese => 0,
        WritingSystem::Chinese => 1,
        WritingSystem::Korean => 2,
        WritingSystem::Cyrillic => 3,
        WritingSystem::Greek => 4,
        WritingSystem::Arabic => 5,
        WritingSystem::Other => 6,
    }
}

fn universal(text: &str) -> String {
    let mut romanized = String::new();
    for letter in text.chars() {
        match non_latin_letter(letter) || non_latin_mark(letter) {
            true => romanized.push_str(deunicode_char(letter).unwrap_or("")),
            false => romanized.push(letter),
        }
    }
    romanized
}

/// Marks that open a group, so the word after them follows without a space. Straight quotes are
/// included since they open as often as they close.
const HUGS_NEXT: &str = "([{<\"'“‘";

/// Marks that open a group and so take a space before them after a word.
const OPENS: &str = "([{<“‘";

/// Writes Han characters as lowercase pinyin with tone marks, one spaced syllable each, and
/// full-width punctuation as its ASCII form so it hugs the syllable before it.
fn chinese(text: &str) -> String {
    let mut romanized = String::new();
    let mut after_break = false;
    for letter in text.chars() {
        if let Some(syllable) = letter.to_pinyin() {
            if romanized
                .chars()
                .next_back()
                .is_some_and(|last| !last.is_whitespace() && !HUGS_NEXT.contains(last))
            {
                romanized.push(' ');
            }
            romanized.push_str(syllable.with_tone());
            after_break = true;
            continue;
        }
        let punctuation = is_full_width_punctuation(letter) && !letter.is_whitespace();
        let mut buffer = [0; 4];
        let written = match (
            punctuation,
            non_latin_letter(letter) || non_latin_mark(letter),
        ) {
            (true, _) => deunicode_char(letter).unwrap_or("").trim(),
            (false, true) => deunicode_char(letter).unwrap_or(""),
            (false, false) => letter.encode_utf8(&mut buffer),
        };
        if after_break
            && written
                .chars()
                .next()
                .is_some_and(|first| first.is_alphanumeric() || OPENS.contains(first))
        {
            romanized.push(' ');
        }
        after_break = (punctuation || letter == '”' || (after_break && letter == '’'))
            && written
                .chars()
                .next_back()
                .is_some_and(|last| !HUGS_NEXT.contains(last));
        romanized.push_str(written);
    }
    romanized
}

fn is_full_width_punctuation(letter: char) -> bool {
    matches!(
        letter as u32,
        0x3000..=0x303f | 0xff01..=0xff0f | 0xff1a..=0xff20 | 0xff3b..=0xff40 | 0xff5b..=0xff65
    )
}

fn non_latin_letter(letter: char) -> bool {
    letter.is_alphabetic() && !latin(letter)
}

/// Whether `letter` is a combining mark of a non-Latin script, such as an Indic virama or nukta,
/// Arabic harakat, Hebrew niqqud or a Thai tone mark. Romanization sends these to `deunicode`
/// so no detached mark is left in the Latin text, while symbols like `฿` stay as written.
fn non_latin_mark(letter: char) -> bool {
    is_combining_mark(letter)
        && matches!(
            letter as u32,
            // Hebrew marks (cantillation, niqqud)
            0x0591..=0x05c7
            // Arabic, Syriac, Thaana, N'Ko, Samaritan, Mandaic and extensions
            | 0x0600..=0x08ff
            // Indic (Devanagari through Sinhala), Thai, Lao, Tibetan, Myanmar
            | 0x0900..=0x109f
            // Khmer, Mongolian, Tai Tham, Balinese, Sundanese, Batak, Lepcha, Vedic
            | 0x1780..=0x18af
            | 0x1a20..=0x1aaf
            | 0x1b00..=0x1c4f
            | 0x1cd0..=0x1cff
            // Devanagari Extended, Javanese, Myanmar Extended, Cham, Tai Viet, Meetei Mayek
            | 0xa8e0..=0xa8ff
            | 0xa980..=0xaaff
            | 0xabc0..=0xabff
        )
}

fn latin(letter: char) -> bool {
    matches!(
        letter as u32,
        0x0041..=0x024f | 0x1d00..=0x1eff | 0x2c60..=0x2c7f | 0xa720..=0xa7ff | 0xab30..=0xab6f
    )
}

fn tidy(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{LyricsLane, Voice};

    use super::*;

    #[test]
    fn romanizes_japanese_with_song_wide_script_detection() {
        let system = detect(["こんにちは世界", "君のそばにいるよ"].into_iter())
            .expect("kana identifies Japanese");

        assert_eq!(
            convert("こんにちは世界", system, &mut Readings::default())
                .as_ref()
                .map(|text| text.text.as_str()),
            Some("konnichiwa sekai")
        );
    }

    #[test]
    fn generates_primary_and_background_romanization() {
        let lines = vec![LyricsLine {
            start: Duration::ZERO,
            end: None,
            text: "Привет".to_owned(),
            romanized: None,
            translated: None,
            words: None,
            secondary: vec![LyricsLane {
                start: Duration::ZERO,
                end: None,
                text: "мир".to_owned(),
                romanized: None,
                translated: None,
                words: None,
            }],
            voice: Voice::Lead,
        }];
        let mut lyrics = Lyrics::Synced {
            lines: lines.into(),
        };

        Romanizer::new(Scripts::ALL).sheet(&mut lyrics);

        let Lyrics::Synced { lines } = &lyrics else {
            unreachable!()
        };
        assert_eq!(
            lines[0].romanized.as_ref().map(|text| text.text.as_str()),
            Some("Privet")
        );
        assert_eq!(
            lines[0].secondary[0]
                .romanized
                .as_ref()
                .map(|text| text.text.as_str()),
            Some("mir")
        );
        assert_eq!(
            lines[0].romanized.as_ref().map(|text| text.writing_system),
            Some(WritingSystem::Cyrillic)
        );
    }

    #[test]
    fn romanizes_cyrillic_locally() {
        let romanized = Romanizer::new(Scripts::ALL)
            .plain("Привет, мир!")
            .expect("Cyrillic is romanized");
        assert_eq!(romanized.text, "Privet, mir!");
        assert_eq!(romanized.writing_system, WritingSystem::Cyrillic);
    }

    #[test]
    fn distinguishes_selectable_writing_systems() {
        let cases = [
            ("你好", WritingSystem::Chinese),
            ("안녕하세요", WritingSystem::Korean),
            ("Γειά", WritingSystem::Greek),
            ("مرحبا", WritingSystem::Arabic),
            ("שלום", WritingSystem::Other),
        ];

        for (text, expected) in cases {
            assert_eq!(detect(std::iter::once(text)), Some(expected));
        }
    }

    #[test]
    fn latin_lyrics_do_not_get_a_duplicate_line() {
        assert_eq!(Romanizer::new(Scripts::ALL).plain("Déjà vu"), None);
    }

    #[test]
    fn devanagari_conjuncts_do_not_leak_virama_or_nukta_into_romanization() {
        let romanized = Romanizer::new(Scripts::ALL)
            .plain("आ रे प्रीतम प्यारे, बंदूक में ना तो गोली मेरे")
            .expect("Devanagari is romanized");

        assert!(!romanized.text.contains('\u{094d}'));
        assert_eq!(
            romanized.text,
            "aa re priitm pyaare, bNduuk meN naa to golii mere"
        );

        let nukta = Romanizer::new(Scripts::ALL)
            .plain("नज़्में")
            .expect("Devanagari with nukta and virama is romanized");
        assert!(nukta.text.is_ascii(), "got {:?}", nukta.text);
    }

    #[test]
    fn arabic_hebrew_and_thai_marks_transliterate_instead_of_leaking() {
        for text in ["مَرْحَبًا", "שָׁלוֹם", "สวัสดี"] {
            let romanized = Romanizer::new(Scripts::ALL)
                .plain(text)
                .expect("non-Latin text is romanized");
            assert!(
                romanized.text.is_ascii(),
                "{text} leaked non-ASCII mark: {:?}",
                romanized.text
            );
        }
    }

    #[test]
    fn symbols_of_non_latin_scripts_stay_as_written() {
        let romanized = Romanizer::new(Scripts::ALL)
            .plain("ราคา ฿100")
            .expect("Thai is romanized");
        assert!(romanized.text.ends_with(" ฿100"), "{:?}", romanized.text);
    }

    #[test]
    fn align_words_maps_one_to_one_when_counts_match() {
        let source = vec![
            LyricsWord {
                start: Duration::from_millis(100),
                end: Duration::from_millis(500),
                text: "Привет".to_owned(),
            },
            LyricsWord {
                start: Duration::from_millis(900),
                end: Duration::from_millis(1400),
                text: "мир".to_owned(),
            },
        ];
        let aligned = align_words("Privet mir", &source).expect("aligned");
        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].text, "Privet");
        assert_eq!(aligned[0].start, Duration::from_millis(100));
        assert_eq!(aligned[0].end, Duration::from_millis(500));
        assert_eq!(aligned[1].text, "mir");
        assert_eq!(aligned[1].start, Duration::from_millis(900));
        assert_eq!(aligned[1].end, Duration::from_millis(1400));
    }

    #[test]
    fn align_words_preserves_pauses_and_proportions_when_counts_differ() {
        // 4 characters total: "こん" (2 chars, 0..1000ms), pause, "世界" (2 chars, 2000..3000ms)
        let source = vec![
            LyricsWord {
                start: Duration::from_millis(0),
                end: Duration::from_millis(1000),
                text: "こん".to_owned(),
            },
            LyricsWord {
                start: Duration::from_millis(2000),
                end: Duration::from_millis(3000),
                text: "世界".to_owned(),
            },
        ];
        // 3 romanized tokens of equal length (2 chars each): [0..1/3], [1/3..2/3], [2/3..1]
        let aligned = align_words("aa bb cc", &source).expect("aligned");
        assert_eq!(aligned.len(), 3);
        assert_eq!(aligned[0].start, Duration::from_millis(0));
        assert!(aligned[0].end < Duration::from_millis(1000));
        assert!(aligned[2].start >= Duration::from_millis(2000));
        assert_eq!(aligned[2].end, Duration::from_millis(3000));
    }

    #[test]
    fn align_words_returns_none_for_degenerate_or_empty_timings() {
        assert_eq!(align_words("hello", &[]), None);
        assert_eq!(
            align_words(
                "hello",
                &[LyricsWord {
                    start: Duration::from_secs(1),
                    end: Duration::from_secs(1),
                    text: "안녕".to_owned(),
                }]
            ),
            None
        );
    }

    #[test]
    fn romanizer_populates_aligned_words_on_worded_synced_lines() {
        let lines = vec![LyricsLine {
            start: Duration::ZERO,
            end: Some(Duration::from_secs(2)),
            text: "こんにちは世界".to_owned(),
            romanized: None,
            translated: None,
            words: Some(vec![
                LyricsWord {
                    start: Duration::from_millis(0),
                    end: Duration::from_millis(1200),
                    text: "こんにちは".to_owned(),
                },
                LyricsWord {
                    start: Duration::from_millis(1200),
                    end: Duration::from_millis(2000),
                    text: "世界".to_owned(),
                },
            ]),
            secondary: Vec::new(),
            voice: Voice::Lead,
        }];
        let mut lyrics = Lyrics::Synced {
            lines: lines.into(),
        };

        Romanizer::new(Scripts::ALL).sheet(&mut lyrics);

        let Lyrics::Synced { lines } = &lyrics else {
            unreachable!()
        };
        let romanized = lines[0].romanized.as_ref().expect("romanized");
        assert_eq!(romanized.text, "konnichiwa sekai");
        let words = romanized.words.as_ref().expect("aligned words");
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "konnichiwa");
        assert_eq!(words[0].start, Duration::from_millis(0));
        assert_eq!(words[0].end, Duration::from_millis(1200));
        assert_eq!(words[1].text, "sekai");
        assert_eq!(words[1].start, Duration::from_millis(1200));
        assert_eq!(words[1].end, Duration::from_millis(2000));
    }
}
