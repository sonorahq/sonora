use std::collections::HashMap;

use deunicode::deunicode_char;
use pinyin::ToPinyin as _;
use unicode_normalization::char::is_combining_mark;

use music::{Lyrics, LyricsHit, LyricsLane, LyricsLine, LyricsWord, RomanizedText, WritingSystem};

use super::japanese::Readings;

/// The most bytes of a line that is romanized. A Japanese line is read again from every change of
/// script on, so its cost grows with the square of its length.
const LONGEST_LINE: usize = 2_000;

/// The most pairs of letters compared to time a romanization. Each takes eight bytes while it lasts.
const COMPARED: usize = 2_000_000;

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

/// How a listener reads lyrics that have a romanization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// The writing systems shown with their romanization.
    pub scripts: Scripts,
    /// Whether the romanization is the main line and the original text stands under it.
    pub romanized_first: bool,
}

/// One text of a line and, where the source times them, when its words are sung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wording<'a> {
    pub text: &'a str,
    pub words: Option<&'a [LyricsWord]>,
}

/// The texts of a line in the order they are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stacked<'a> {
    pub main: Wording<'a>,
    /// The other text, for a line with a romanization the listener reads.
    pub under: Option<Wording<'a>>,
}

impl Reading {
    pub fn line(self, line: &LyricsLine) -> Stacked<'_> {
        self.stack(&line.text, line.words.as_deref(), line.romanized.as_ref())
    }

    pub fn lane(self, lane: &LyricsLane) -> Stacked<'_> {
        self.stack(&lane.text, lane.words.as_deref(), lane.romanized.as_ref())
    }

    /// The lines of unsynced lyrics, each with its line of the romanization.
    pub fn plain<'a>(
        self,
        text: &'a str,
        romanized: Option<&'a RomanizedText>,
    ) -> impl Iterator<Item = Stacked<'a>> {
        let mut readings = romanized
            .filter(|romanized| self.scripts.contains(romanized.writing_system))
            .map_or("", |romanized| romanized.text.as_str())
            .lines();
        let bare = |text| Wording { text, words: None };
        text.lines()
            .map(move |line| self.order(bare(line), readings.next().map(bare)))
    }

    fn stack<'a>(
        self,
        text: &'a str,
        words: Option<&'a [LyricsWord]>,
        romanized: Option<&'a RomanizedText>,
    ) -> Stacked<'a> {
        let romanized = romanized
            .filter(|romanized| self.scripts.contains(romanized.writing_system))
            .map(|romanized| Wording {
                text: &romanized.text,
                words: romanized.words.as_deref(),
            });
        self.order(Wording { text, words }, romanized)
    }

    fn order<'a>(self, original: Wording<'a>, romanized: Option<Wording<'a>>) -> Stacked<'a> {
        match romanized.filter(|romanized| !romanized.text.is_empty()) {
            Some(romanized) if self.romanized_first => Stacked {
                main: romanized,
                under: Some(original),
            },
            romanized => Stacked {
                main: original,
                under: romanized,
            },
        }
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
            Lyrics::Plain { text, romanized } => {
                if romanized.is_none() {
                    *romanized = self.plain(text);
                }
            }
            Lyrics::Synced { lines } => {
                if lines.iter().any(romanized) {
                    return;
                }
                let Some(system) = self.wanted(texts(&lines[..])) else {
                    return;
                };
                let mut fresh = lines.to_vec();
                let mut gained = false;
                for line in &mut fresh {
                    line.romanized = self.sung(&line.text, line.words.as_deref(), system);
                    gained |= line.romanized.is_some();
                    for lane in &mut line.secondary {
                        lane.romanized = self.sung(&lane.text, lane.words.as_deref(), system);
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
            words: None,
            writing_system: system,
        })
    }

    /// The romanization of a synced line, timed by the line's own `words` where it has any.
    fn sung(
        &mut self,
        text: &str,
        words: Option<&[LyricsWord]>,
        system: WritingSystem,
    ) -> Option<RomanizedText> {
        let mut romanized = self.line(text, system)?;
        romanized.words = words.and_then(|words| {
            let alone = words
                .iter()
                .filter(|word| !word.text.trim().is_empty())
                .map(|word| {
                    let read = self.line(&word.text, system);
                    (
                        word,
                        read.map_or_else(|| tidy(&word.text), |read| read.text),
                    )
                })
                .collect::<Vec<_>>();
            timed(&romanized.text, &alone)
        });
        Some(romanized)
    }

    /// The writing system of a sheet's texts, when it is one of the scripts.
    fn wanted<'a>(&self, texts: impl Iterator<Item = &'a str>) -> Option<WritingSystem> {
        detect(texts).filter(|system| self.scripts.contains(*system))
    }

    fn line(&mut self, text: &str, system: WritingSystem) -> Option<RomanizedText> {
        if text.len() > LONGEST_LINE || !text.chars().any(non_latin_letter) {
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
        words: None,
        writing_system: system,
    })
}

/// Splits the romanization `text` of a line into parts sung with the line's own words, given with
/// what each reads as on its own. A word can read differently inside its line, so the two spellings
/// are aligned and a word starts where the letters around its start are. A word left with no letters
/// gives its time to the part before it.
/// `None` for a line longer than [`COMPARED`] allows.
fn timed(text: &str, words: &[(&LyricsWord, String)]) -> Option<Vec<LyricsWord>> {
    let letters = |text: &str| -> Vec<char> {
        text.chars()
            .filter(|letter| !letter.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let mut alone = Vec::new();
    let mut starts = Vec::with_capacity(words.len());
    for (_, read) in words {
        starts.push(alone.len());
        alone.extend(letters(read));
    }
    // the letters of `text`, each with the byte it starts at
    let places = text
        .char_indices()
        .filter(|(_, letter)| !letter.is_whitespace())
        .flat_map(|(at, letter)| letter.to_lowercase().map(move |letter| (at, letter)))
        .collect::<Vec<_>>();
    let whole = places.iter().map(|(_, letter)| *letter).collect::<Vec<_>>();
    if (alone.len() + 1).saturating_mul(whole.len() + 1) > COMPARED {
        return None;
    }
    let shared = shared_letters(&alone, &whole);
    let cuts = starts
        .iter()
        .map(|&start| match start {
            0 => 0,
            _ => {
                let cut = carried(start, &shared, alone.len(), whole.len());
                places.get(cut).map_or(text.len(), |(at, _)| *at)
            }
        })
        .collect::<Vec<_>>();

    let mut parts: Vec<LyricsWord> = Vec::with_capacity(words.len());
    let mut opening = None;
    for (index, (word, _)) in words.iter().enumerate() {
        let end = cuts.get(index + 1).copied().unwrap_or(text.len());
        let part = &text[cuts[index]..end];
        match (part.is_empty(), parts.last_mut()) {
            (true, Some(last)) => last.end = last.end.max(word.end),
            (true, None) => opening = opening.or(Some(word.start)),
            (false, _) => parts.push(LyricsWord {
                start: opening.take().unwrap_or(word.start),
                end: word.end,
                text: part.to_owned(),
            }),
        }
    }
    (!parts.is_empty()).then_some(parts)
}

/// The letters `from` and `to` share in the cheapest way to edit one into the other, as pairs of
/// their places in order.
fn shared_letters(from: &[char], to: &[char]) -> Vec<(usize, usize)> {
    let width = to.len() + 1;
    // costs[i * width + j] is the price of editing `from[i..]` into `to[j..]`
    let mut costs = vec![0usize; (from.len() + 1) * width];
    let at = |i: usize, j: usize| i * width + j;
    for i in (0..=from.len()).rev() {
        for j in (0..=to.len()).rev() {
            costs[at(i, j)] = match (from.get(i), to.get(j)) {
                (Some(left), Some(right)) => {
                    let kept = costs[at(i + 1, j + 1)] + usize::from(left != right);
                    kept.min(costs[at(i + 1, j)] + 1)
                        .min(costs[at(i, j + 1)] + 1)
                }
                _ => from.len() - i + to.len() - j,
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut shared = Vec::new();
    while i < from.len() && j < to.len() {
        let cost = costs[at(i, j)];
        if from[i] == to[j] && cost == costs[at(i + 1, j + 1)] {
            shared.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if cost == costs[at(i + 1, j + 1)] + 1 {
            (i, j) = (i + 1, j + 1);
        } else if cost == costs[at(i + 1, j)] + 1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    shared
}

/// Where the place `at` of one spelling, `from` letters long, falls in the other, `to` letters
/// long: at its own letter where they share it, else in proportion between the shared letters
/// around it.
fn carried(at: usize, shared: &[(usize, usize)], from: usize, to: usize) -> usize {
    let next = shared.partition_point(|&(place, _)| place < at);
    let (left, near) = match next.checked_sub(1) {
        Some(before) => (shared[before].0 + 1, shared[before].1 + 1),
        None => (0, 0),
    };
    let (right, far) = shared.get(next).copied().unwrap_or((from, to));
    match right > left {
        true => near + ((at - left) * (far - near) + (right - left) / 2) / (right - left),
        false => far,
    }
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
            words: None,
            secondary: vec![LyricsLane {
                start: Duration::ZERO,
                end: None,
                text: "мир".to_owned(),
                romanized: None,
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

    /// `text` romanized with its words timed one second each, as the parts of the romanization
    /// and the second each starts at.
    fn parts(words: &[&str], system: WritingSystem) -> Vec<(String, u64)> {
        let timed: Vec<LyricsWord> = words
            .iter()
            .zip(0..)
            .map(|(word, second)| LyricsWord {
                start: Duration::from_secs(second),
                end: Duration::from_secs(second + 1),
                text: (*word).to_owned(),
            })
            .collect();
        let romanized = Romanizer::new(Scripts::ALL)
            .sung(&words.concat(), Some(&timed), system)
            .expect("the line is romanized");
        let parts = romanized.words.expect("the words are timed");
        assert_eq!(
            parts
                .iter()
                .map(|part| part.text.as_str())
                .collect::<String>(),
            romanized.text,
            "the parts make up the line"
        );
        parts
            .into_iter()
            .map(|part| (part.text, part.start.as_secs()))
            .collect()
    }

    fn told(parts: &[(&str, u64)]) -> Vec<(String, u64)> {
        parts
            .iter()
            .map(|(text, start)| ((*text).to_owned(), *start))
            .collect()
    }

    #[test]
    fn a_romanization_is_sung_with_the_words_it_comes_from() {
        assert_eq!(
            parts(&["안녕", "하세요 ", "세계"], WritingSystem::Korean),
            told(&[("annyeong", 0), ("haseyo ", 1), ("segye", 2)])
        );
        assert_eq!(
            parts(&["你", "好", "，", "世界"], WritingSystem::Chinese),
            told(&[("nǐ ", 0), ("hǎo", 1), (", ", 2), ("shì jiè", 3)])
        );
        assert_eq!(
            parts(&["こん", "にち", "は", "世", "界"], WritingSystem::Japanese),
            told(&[("kon", 0), ("nichi", 1), ("wa ", 2), ("se", 3), ("kai", 4)])
        );
    }

    /// 今日 reads "kyou" together and "ima" and "hi" apart, so its two parts share the word.
    #[test]
    fn a_word_read_together_is_shared_between_its_timed_parts() {
        let parts = parts(&["今", "日", "も", "君", "と"], WritingSystem::Japanese);
        assert_eq!(parts.len(), 5, "{parts:?}");
        assert_eq!(
            format!("{}{}", parts[0].0, parts[1].0).trim(),
            "kyou",
            "{parts:?}"
        );
        assert_eq!(parts[3], ("kimi ".to_owned(), 3));
    }

    #[test]
    fn a_word_without_letters_gives_its_time_to_the_part_before_it() {
        let words = [("при", 0), ("ь", 1), ("вет", 2)].map(|(text, second)| LyricsWord {
            start: Duration::from_secs(second),
            end: Duration::from_secs(second + 1),
            text: text.to_owned(),
        });
        let read = ["pri", "", "vet"].map(str::to_owned);
        let alone = words.iter().zip(read).collect::<Vec<_>>();
        let parts = timed("privet", &alone).expect("the line has letters");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].end, Duration::from_secs(2));
        assert_eq!(parts[1].start, Duration::from_secs(2));
    }

    #[test]
    fn a_romanization_first_reading_swaps_only_the_scripts_it_shows() {
        let line = LyricsLine {
            text: "мир".to_owned(),
            romanized: convert("мир", WritingSystem::Cyrillic, &mut Readings::default()),
            ..LyricsLine::default()
        };
        let read = |scripts, romanized_first| {
            let stacked = Reading {
                scripts,
                romanized_first,
            }
            .line(&line);
            (stacked.main.text, stacked.under.map(|under| under.text))
        };
        assert_eq!(read(Scripts::ALL, false), ("мир", Some("mir")));
        assert_eq!(read(Scripts::ALL, true), ("mir", Some("мир")));
        assert_eq!(read(Scripts::NONE, true), ("мир", None));
    }

    /// Anyone can publish a sheet. These took gigabytes or the whole stack, which ends the app.
    #[test]
    fn a_line_no_song_has_is_shown_without_a_romanization() {
        for (line, words) in [
            ("では", 20_000),
            ("漢か", 20_000),
            ("가", 20_000),
            ("가", 600),
        ] {
            let words: Vec<LyricsWord> = (0..words)
                .map(|at| LyricsWord {
                    start: Duration::from_millis(at),
                    end: Duration::from_millis(at + 1),
                    text: line.to_owned(),
                })
                .collect();
            let mut sheet = Lyrics::Synced {
                lines: vec![LyricsLine {
                    text: words.iter().map(|word| word.text.as_str()).collect(),
                    words: Some(words),
                    ..LyricsLine::default()
                }]
                .into(),
            };
            Romanizer::new(Scripts::ALL).sheet(&mut sheet);
        }
        let tails = "では".repeat(300);
        let read = convert(&tails, WritingSystem::Japanese, &mut Readings::default());
        assert!(read.is_some_and(|read| read.text.contains("dewa")));
    }
}
