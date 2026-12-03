use std::collections::HashMap;
use std::sync::LazyLock;

const READINGS: &[(&str, &str, &str)] = &[
    ("君", "", "きみ"),
    ("月", "", "つき"),
    ("人", "", "ひと"),
    ("名", "", "な"),
    ("日", "", "ひ"),
    ("愛", "して", "あい"),
    ("愛", "した", "あい"),
    ("愛", "しま", "あい"),
    ("降", "っ", "ふ"),
];

const CASE: &[&str] = &[
    "から", "まで", "より", "では", "には", "とは", "は", "が", "を", "に", "へ", "と", "の",
];

const AUX: &[&str] = &[
    "なんだ",
    "なんて",
    "なんか",
    "だから",
    "だけど",
    "だけ",
    "でも",
    "ので",
    "のに",
    "けど",
    "です",
    "だ",
    "で",
];

const FINALS: &[char] = &['よ', 'ね'];

const LONE: &[&str] = &[
    "も", "や", "か", "ね", "よ", "さ", "な", "わ", "ぞ", "ば", "ら",
];

const KEEP: &[&str] = &[
    "こと", "もの", "ひと", "あと", "そと", "おと", "もと", "なに", "みの", "その",
];

const TAILS: &[(&str, &str)] = &[("では", "dewa"), ("には", "niwa"), ("とは", "towa")];

const WORDS: &[(&str, &str)] = &[
    ("は", "wa"),
    ("へ", "e"),
    ("を", "o"),
    ("こんにちは", "konnichiwa"),
    ("こんばんは", "konbanwa"),
];

const MARKS: &[(char, &str)] = &[
    ('、', ","),
    ('。', "."),
    ('，', ","),
    ('．', "."),
    ('！', "!"),
    ('？', "?"),
    ('：', ":"),
    ('；', ";"),
    ('（', "("),
    ('）', ")"),
    ('「', "\""),
    ('」', "\""),
    ('『', "\""),
    ('』', "\""),
    ('・', " "),
];

const HEPBURN: &[(&str, &str)] = &[
    ("きゃ", "kya"),
    ("きゅ", "kyu"),
    ("きょ", "kyo"),
    ("しゃ", "sha"),
    ("しゅ", "shu"),
    ("しょ", "sho"),
    ("ちゃ", "cha"),
    ("ちゅ", "chu"),
    ("ちょ", "cho"),
    ("にゃ", "nya"),
    ("にゅ", "nyu"),
    ("にょ", "nyo"),
    ("ひゃ", "hya"),
    ("ひゅ", "hyu"),
    ("ひょ", "hyo"),
    ("みゃ", "mya"),
    ("みゅ", "myu"),
    ("みょ", "myo"),
    ("りゃ", "rya"),
    ("りゅ", "ryu"),
    ("りょ", "ryo"),
    ("ぎゃ", "gya"),
    ("ぎゅ", "gyu"),
    ("ぎょ", "gyo"),
    ("じゃ", "ja"),
    ("じゅ", "ju"),
    ("じょ", "jo"),
    ("ぢゃ", "ja"),
    ("ぢゅ", "ju"),
    ("ぢょ", "jo"),
    ("びゃ", "bya"),
    ("びゅ", "byu"),
    ("びょ", "byo"),
    ("ぴゃ", "pya"),
    ("ぴゅ", "pyu"),
    ("ぴょ", "pyo"),
    ("ふぁ", "fa"),
    ("ふぃ", "fi"),
    ("ふぇ", "fe"),
    ("ふぉ", "fo"),
    ("ふゅ", "fyu"),
    ("うぃ", "wi"),
    ("うぇ", "we"),
    ("うぉ", "wo"),
    ("ゔぁ", "va"),
    ("ゔぃ", "vi"),
    ("ゔぇ", "ve"),
    ("ゔぉ", "vo"),
    ("てぃ", "ti"),
    ("でぃ", "di"),
    ("とぅ", "tu"),
    ("どぅ", "du"),
    ("しぇ", "she"),
    ("じぇ", "je"),
    ("ちぇ", "che"),
    ("つぁ", "tsa"),
    ("つぃ", "tsi"),
    ("つぇ", "tse"),
    ("つぉ", "tso"),
    ("あ", "a"),
    ("い", "i"),
    ("う", "u"),
    ("え", "e"),
    ("お", "o"),
    ("か", "ka"),
    ("き", "ki"),
    ("く", "ku"),
    ("け", "ke"),
    ("こ", "ko"),
    ("さ", "sa"),
    ("し", "shi"),
    ("す", "su"),
    ("せ", "se"),
    ("そ", "so"),
    ("た", "ta"),
    ("ち", "chi"),
    ("つ", "tsu"),
    ("て", "te"),
    ("と", "to"),
    ("な", "na"),
    ("に", "ni"),
    ("ぬ", "nu"),
    ("ね", "ne"),
    ("の", "no"),
    ("は", "ha"),
    ("ひ", "hi"),
    ("ふ", "fu"),
    ("へ", "he"),
    ("ほ", "ho"),
    ("ま", "ma"),
    ("み", "mi"),
    ("む", "mu"),
    ("め", "me"),
    ("も", "mo"),
    ("や", "ya"),
    ("ゆ", "yu"),
    ("よ", "yo"),
    ("ら", "ra"),
    ("り", "ri"),
    ("る", "ru"),
    ("れ", "re"),
    ("ろ", "ro"),
    ("わ", "wa"),
    ("ゐ", "i"),
    ("ゑ", "e"),
    ("を", "o"),
    ("が", "ga"),
    ("ぎ", "gi"),
    ("ぐ", "gu"),
    ("げ", "ge"),
    ("ご", "go"),
    ("ざ", "za"),
    ("じ", "ji"),
    ("ず", "zu"),
    ("ぜ", "ze"),
    ("ぞ", "zo"),
    ("だ", "da"),
    ("ぢ", "ji"),
    ("づ", "zu"),
    ("で", "de"),
    ("ど", "do"),
    ("ば", "ba"),
    ("び", "bi"),
    ("ぶ", "bu"),
    ("べ", "be"),
    ("ぼ", "bo"),
    ("ぱ", "pa"),
    ("ぴ", "pi"),
    ("ぷ", "pu"),
    ("ぺ", "pe"),
    ("ぽ", "po"),
    ("ゔ", "vu"),
    ("ぁ", "a"),
    ("ぃ", "i"),
    ("ぅ", "u"),
    ("ぇ", "e"),
    ("ぉ", "o"),
    ("ゃ", "ya"),
    ("ゅ", "yu"),
    ("ょ", "yo"),
    ("ゎ", "wa"),
];

/// The mark that repeats the kanji before it, which kakasi reads as that kanji.
const ITERATION: char = '々';

/// [`HEPBURN`] sorted by its kana, a lone kana with no second letter, so a lookup copies nothing.
static SOUNDS: LazyLock<Vec<Sound>> = LazyLock::new(|| {
    let mut sounds: Vec<_> = HEPBURN
        .iter()
        .map(|(kana, sound)| {
            let mut letters = kana.chars();
            ((letters.next().unwrap_or_default(), letters.next()), *sound)
        })
        .collect();
    sounds.sort_unstable_by_key(|(kana, _)| *kana);
    sounds
});

/// A kana, or a kana and the small one read with it, and its romaji.
type Sound = ((char, Option<char>), &'static str);

/// The hiragana kakasi reads for every text it was handed, so a text met again, such as a kanji
/// in each chorus or a line ending shared by two lines, is read once.
#[derive(Default)]
pub(crate) struct Readings(HashMap<String, String>);

impl Readings {
    fn of(&mut self, text: &str) -> &str {
        if !self.0.contains_key(text) {
            let kana = kakasi::convert(text).hiragana;
            self.0.insert(text.to_owned(), kana);
        }
        &self.0[text]
    }
}

/// Groups source characters by how they join romanized words.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Script {
    Kanji,
    Kata,
    Kana,
    Mark,
    Open,
    Gap,
}

impl Script {
    fn content(self) -> bool {
        matches!(self, Self::Kanji | Self::Kata)
    }
}

/// Keeps a source run with its contextual reading and attachment to the following kana.
#[derive(Debug, PartialEq)]
struct Piece {
    script: Script,
    source: String,
    kana: String,
    bound: bool,
}

/// Writes a line in Hepburn romaji, reading its kanji through `readings`.
pub(super) fn romanize(text: &str, readings: &mut Readings) -> String {
    let pieces = match pieces(text, readings) {
        Ok(pieces) => pieces,
        Err(kana) => {
            return polish(
                &kana
                    .split_whitespace()
                    .map(roman)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
    };
    let words = words(&pieces);
    polish(
        &words
            .iter()
            .map(|word| roman(word))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn kanji(letter: char) -> bool {
    matches!(letter as u32, 0x3005 | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff)
}

pub(super) fn kana(letter: char) -> bool {
    hiragana(letter) || katakana(letter)
}

fn katakana(letter: char) -> bool {
    matches!(letter as u32, 0x30a1..=0x30fa | 0xff66..=0xff9d)
}

fn hiragana(letter: char) -> bool {
    matches!(letter as u32, 0x3041..=0x309f)
}

/// Separates opening punctuation so it joins the following word rather than the preceding one.
fn script_of(letter: char) -> Script {
    match letter {
        _ if letter.is_whitespace() => Script::Gap,
        '「' | '『' | '（' | '(' | '[' | '［' | '{' | '｛' => Script::Open,
        _ if kanji(letter) => Script::Kanji,
        _ if katakana(letter) || letter == 'ー' => Script::Kata,
        _ if hiragana(letter) => Script::Kana,
        _ => Script::Mark,
    }
}

fn runs(source: &str) -> Vec<(usize, usize, Script)> {
    let mut runs: Vec<(usize, usize, Script)> = Vec::new();
    for (index, letter) in source.char_indices() {
        let script = script_of(letter);
        match runs.last_mut() {
            Some((_, end, last)) if *last == script && script != Script::Gap => {
                *end = index + letter.len_utf8();
            }
            _ => runs.push((index, index + letter.len_utf8(), script)),
        }
    }
    runs
}

/// Splits a line into runs of one script, each with the kana kakasi reads for it where the rest
/// of the line follows. A run's reading is what reading from its start adds to reading from the
/// next run's start. When those readings do not add up to the whole line's, the line is read as
/// one, and that whole reading comes back as the error.
fn pieces(source: &str, readings: &mut Readings) -> Result<Vec<Piece>, String> {
    let runs = runs(source);
    let mut suffixes = vec![String::new(); runs.len() + 1];
    for (index, (start, end, _)) in runs.iter().enumerate().rev() {
        let (head, rest) = (&source[*start..*end], &source[*end..]);
        // kakasi passes ASCII and spaces through unchanged and starts afresh after them, so the
        // line from such a run on reads as the run followed by the reading of the line after it
        suffixes[index] = match inert(head) && untethered(rest) {
            true => format!("{}{}", readings.of(head), suffixes[index + 1]),
            false => readings.of(&source[*start..]).to_owned(),
        };
    }
    let counts: Vec<usize> = suffixes
        .iter()
        .map(|suffix| suffix.chars().count())
        .collect();

    let mut pieces: Vec<Piece> = Vec::with_capacity(runs.len());
    for (index, (start, end, script)) in runs.iter().enumerate() {
        let Some(take) = counts[index].checked_sub(counts[index + 1]) else {
            return Err(suffixes.swap_remove(0));
        };
        let source = source[*start..*end].to_owned();
        let kana: String = suffixes[index].chars().take(take).collect();
        let bound = *script == Script::Kanji && readings.of(&source) != kana;
        pieces.push(Piece {
            script: *script,
            source,
            kana,
            bound,
        });
    }

    let joined: String = pieces.iter().map(|piece| piece.kana.as_str()).collect();
    if joined != suffixes[0] {
        return Err(suffixes.swap_remove(0));
    }

    for index in 0..pieces.len() {
        if let Some(reading) = reading(&pieces, index) {
            pieces[index].kana = reading;
        }
    }
    Ok(pieces)
}

/// Whether kakasi reads `text` as it is, letter for letter, and leaves nothing pending after it:
/// ASCII and spaces.
fn inert(text: &str) -> bool {
    text.chars()
        .all(|letter| letter.is_ascii() || letter.is_whitespace())
}

/// Whether kakasi reads `rest` the same on its own as after other text. An iteration mark stands
/// for the letter as many places back as its group is long, which can reach before `rest` only
/// when the group starts that close to its beginning.
fn untethered(rest: &str) -> bool {
    let mut group: Option<(usize, usize)> = None;
    for (at, letter) in rest.chars().enumerate() {
        match (letter == ITERATION, group.as_mut()) {
            (true, Some((_, length))) => *length += 1,
            (true, None) => group = Some((at, 1)),
            (false, Some((start, length))) if *start < *length => return false,
            (false, Some(_)) => group = None,
            (false, None) => {}
        }
    }
    group.is_none_or(|(start, length)| start >= length)
}

fn reading(pieces: &[Piece], index: usize) -> Option<String> {
    let piece = &pieces[index];
    if piece.script != Script::Kanji {
        return None;
    }
    if pieces
        .get(index.wrapping_sub(1))
        .and_then(|before| before.source.chars().next_back())
        .is_some_and(|letter| letter.is_ascii_digit())
    {
        return None;
    }
    let next = pieces
        .get(index + 1)
        .filter(|next| next.script == Script::Kana)
        .map(|next| next.kana.as_str())
        .unwrap_or_default();
    READINGS
        .iter()
        .find(|(kanji, after, _)| *kanji == piece.source && next.starts_with(after))
        .map(|(_, _, reading)| (*reading).to_owned())
}

/// Groups contextual readings into words while keeping punctuation beside its text.
fn words(pieces: &[Piece]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut previous: Option<&Piece> = None;
    for piece in pieces {
        match piece.script {
            Script::Gap => {}
            Script::Open => words.push(piece.source.clone()),
            Script::Mark => match piece.source.chars().any(char::is_alphanumeric) {
                true => words.push(piece.source.clone()),
                false => attach(&mut words, &piece.source),
            },
            Script::Kanji | Script::Kata => words.push(piece.kana.clone()),
            Script::Kana => {
                let follows = previous.is_some_and(|before| before.script.content());
                let bound = previous.is_some_and(|before| before.bound);
                let mut fresh = !follows;
                for part in around(&piece.kana) {
                    match part == "を" {
                        true => {
                            words.push(part);
                            fresh = true;
                        }
                        false => match fresh {
                            true => words.push(part),
                            false => split(&part, &mut words, bound),
                        },
                    }
                }
            }
        }
        previous = Some(piece);
    }
    joined(words)
}

fn joined(words: Vec<String>) -> Vec<String> {
    let mut merged: Vec<String> = Vec::with_capacity(words.len());
    for word in words {
        match merged.last().is_some_and(|last| opening(last)) {
            true => {
                let head = merged.pop().unwrap_or_default();
                merged.push(head + &word);
            }
            false => merged.push(word),
        }
    }
    merged
}

/// Recognizes punctuation that attaches to the following word.
fn opening(word: &str) -> bool {
    word.chars().all(|letter| {
        matches!(
            letter,
            '「' | '『' | '（' | '(' | '[' | '［' | '{' | '｛' | '"'
        )
    })
}

fn around(run: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = run;
    while let Some(at) = rest.find('を') {
        if at > 0 {
            parts.push(rest[..at].to_owned());
        }
        parts.push("を".to_owned());
        rest = &rest[at + 'を'.len_utf8()..];
    }
    if !rest.is_empty() {
        parts.push(rest.to_owned());
    }
    parts
}

fn split(run: &str, words: &mut Vec<String>, bound: bool) {
    if LONE.contains(&run) {
        words.push(run.to_owned());
        return;
    }
    let mut rest = run;
    let mut opened = false;
    if !bound {
        if let Some(particle) = CASE.iter().find(|particle| rest.starts_with(**particle)) {
            words.push((*particle).to_owned());
            rest = &rest[particle.len()..];
            opened = true;
        } else if let Some(particle) = AUX
            .iter()
            .find(|particle| rest.starts_with(**particle))
            .filter(|particle| particle.chars().count() > 1 || detachable(words))
        {
            let finals: String = rest[particle.len()..]
                .chars()
                .take_while(|letter| FINALS.contains(letter))
                .collect();
            words.push(format!("{particle}{finals}"));
            rest = &rest[particle.len() + finals.len()..];
            opened = true;
        }
    }

    let (body, particles) = peeled(rest, opened);
    if !body.is_empty() {
        match opened {
            true => words.push(body.to_owned()),
            false => attach(words, body),
        }
    }
    words.extend(particles);
}

fn peeled(run: &str, opened: bool) -> (&str, Vec<String>) {
    let mut body = run;
    let mut particles: Vec<String> = Vec::new();
    while let Some(particle) = peelable(body, opened) {
        body = &body[..body.len() - particle.len()];
        particles.insert(0, particle.to_owned());
        if particle == "だ" || peelable(body, opened) != Some("だ") {
            break;
        }
    }
    (body, particles)
}

fn peelable(run: &str, opened: bool) -> Option<&'static str> {
    let particle = CASE
        .iter()
        .chain(std::iter::once(&"だ"))
        .find(|particle| run.ends_with(**particle))?;
    let body = &run[..run.len() - particle.len()];
    let last = body.chars().next_back();
    let joins = matches!(last, Some('ん') | Some('っ'));
    let vowel = last == Some('い') && *particle == "だ";
    let stranded = opened && !body.is_empty() && body.chars().count() < 2;
    let word = last.is_some_and(|letter| {
        KEEP.iter().any(|kept| {
            kept.strip_prefix(letter)
                .is_some_and(|after| after == *particle)
        })
    });
    (!joins && !vowel && !stranded && !word).then_some(*particle)
}

fn attach(words: &mut Vec<String>, text: &str) {
    match words.last_mut() {
        Some(last) => last.push_str(text),
        None => words.push(text.to_owned()),
    }
}

fn detachable(words: &[String]) -> bool {
    words
        .last()
        .and_then(|word| word.chars().last())
        .is_some_and(|letter| !matches!(letter, 'ん' | 'っ'))
}

fn roman(word: &str) -> String {
    if let Some((_, romaji)) = WORDS.iter().find(|(kana, _)| *kana == word) {
        return (*romaji).to_owned();
    }
    if let Some((tail, romaji)) = TAILS.iter().find(|(tail, _)| word.ends_with(*tail)) {
        return format!("{}{romaji}", roman(&word[..word.len() - tail.len()]));
    }
    let letters: Vec<char> = word.chars().collect();
    let mut romaji = String::with_capacity(word.len());
    let mut index = 0;
    while index < letters.len() {
        match letters[index] {
            'っ' | 'ッ' => {
                match syllable(&letters, index + 1) {
                    Some(next) if next.starts_with("ch") => romaji.push('t'),
                    Some(next) => {
                        if let Some(letter) = next
                            .chars()
                            .next()
                            .filter(|letter| !matches!(letter, 'a' | 'i' | 'u' | 'e' | 'o'))
                        {
                            romaji.push(letter);
                        }
                    }
                    None => {}
                }
                index += 1;
            }
            'ん' | 'ン' => {
                romaji.push('n');
                if syllable(&letters, index + 1)
                    .and_then(|next| next.chars().next())
                    .is_some_and(|letter| matches!(letter, 'a' | 'i' | 'u' | 'e' | 'o' | 'y'))
                {
                    romaji.push('\'');
                }
                index += 1;
            }
            'ー' => {
                if let Some(last) = romaji.chars().next_back() {
                    romaji.push(last);
                }
                index += 1;
            }
            letter => {
                // a kana and the small one after it read together, a lone last kana alone
                match sound(letter, letters.get(index + 1).copied()) {
                    Some(sound) => {
                        romaji.push_str(sound);
                        index += 2;
                    }
                    None => {
                        match sound(letter, None) {
                            Some(sound) => romaji.push_str(sound),
                            None => match MARKS.iter().find(|(mark, _)| *mark == letter) {
                                Some((_, ascii)) => romaji.push_str(ascii),
                                None => romaji.push(letter),
                            },
                        }
                        index += 1;
                    }
                }
            }
        }
    }
    romaji
}

/// The sound of the kana at `index`, read together with the small kana after it when the two
/// make one.
fn syllable(letters: &[char], index: usize) -> Option<&'static str> {
    let first = *letters.get(index)?;
    letters
        .get(index + 1)
        .and_then(|second| sound(first, Some(*second)))
        .or_else(|| sound(first, None))
}

/// The romaji [`HEPBURN`] gives a kana, or a kana and the letter after it.
fn sound(first: char, second: Option<char>) -> Option<&'static str> {
    SOUNDS
        .binary_search_by_key(&(first, second), |(kana, _)| *kana)
        .ok()
        .map(|at| SOUNDS[at].1)
}

fn polish(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" ,", ",")
        .replace(" .", ".")
        .replace(" !", "!")
        .replace(" ?", "?")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines with their romanization as it was before kakasi readings were shared and cut at
    /// ASCII and spaces. A line that needs no romanization reads blank.
    const SUNG: &[(&str, &str)] = &[
        ("君の声が聞こえる夜に", "kimi no koe ga kikoeru yoru ni"),
        ("僕は一人で歩いていた", "boku wa hitori de aruiteita"),
        ("愛してるって言えなくて", "aishiterutte ienakute"),
        (
            "雨が降ってきた、傘もないのに",
            "ame ga futtekita, kasamonaino ni",
        ),
        (
            "「さよなら」なんて言わないで",
            "\"sayonara\" nante iwanaide",
        ),
        (
            "キラキラ光る星を見上げて",
            "kirakira hikaru hoshi o miagete",
        ),
        (
            "明日へ向かって走り出そう！",
            "ashita e mukatte hashiri dasou!",
        ),
        (
            "時々思い出す あの日の空",
            "tokidokiomoi dasu ano hi no sora",
        ),
        ("心の中で叫んでいる", "kokoro no naka de sakendeiru"),
        ("Baby, I love you 君だけを", "Baby, I love you kimi dake o"),
        ("もう一度だけ会いたいよ", "mou ichido dake aitaiyo"),
        (
            "夢の中で踊ろう Dancing all night",
            "yume no naka de odorou Dancing all night",
        ),
        ("ありがとう、そしてごめんね", "arigatou, soshitegomenne"),
        (
            "遠い街のネオンが揺れている",
            "tooi machi no neon ga yureteiru",
        ),
        (
            "誰にも言えない秘密があるんだ",
            "dare ni mo ienai himitsu ga arunda",
        ),
        ("今日は月がきれいですね", "konnichi wa tsuki ga kireidesune"),
        ("人々の波に流されて", "hitobito no nami ni nagasarete"),
        ("涙を拭いて 笑顔を見せて", "namida o nuguite egao o misete"),
        ("ずっとずっと待っているから", "zuttozutto matteiru kara"),
        (
            "新しい世界へ飛び込んでいこう",
            "atarashii sekai e tobi kondeikou",
        ),
        ("ラララ 歌おう 一緒に", "rarara utaou issho ni"),
        ("こんにちは、新しい朝", "konnichiha, atarashii asa"),
        ("寂しくなんかないさ", "sabishikunankanaisa"),
        (
            "君と僕の物語は まだ終わらない",
            "kimi to boku no monogatari wa mada owaranai",
        ),
        (
            "3時のバスに乗って海へ行こう",
            "3 toki no basu ni notte umi e ikou",
        ),
        (
            "ファンタジーみたいな恋をしたい",
            "fantajiimitaina koi o shitai",
        ),
        (
            "「好きだよ」って伝えたいんだ",
            "\"sukidayo\" tte tsutaetainda",
        ),
        (
            "季節は巡り また春が来る",
            "kisetsu wa meguri mata haru ga kuru",
        ),
        ("消えないで このままで", "kienaide konomamade"),
        ("星降る夜に願いをかけた", "hoshifuru yoru ni negai o kaketa"),
        ("すごーい！ラーメン食べたい", "sugo i! raamen tabetai"),
        (
            "ヴァイオリンとチェロのハーモニー",
            "vaiorin to chero no haamonii",
        ),
        (
            "ティーカップにディナーのシェフ",
            "tiikappu ni dinaa no shefu",
        ),
        (
            "トゥモロー、ドゥー・ユー・ウォント・ミー？",
            "tumoroo, duu yuu wonto mii?",
        ),
        (
            "ウィンドウの外にウェディングベル",
            "windou no soto ni wedinguberu",
        ),
        (
            "ツァラトゥストラはジェットコースター",
            "tsaratusutora wa jettokoosutaa",
        ),
        (
            "待っちゃだめ、きゃあきゃあ騒いで",
            "matchadame, kyaakyaa sawaide",
        ),
        ("原因はきんようびの雨", "gen'in wa kin'youbi no ame"),
        ("こんばんは 名前を教えて", "konbanwa namae o oshiete"),
        (
            "日が昇る前に 月が沈む",
            "hi ga noboru mae ni tsuki ga shizumu",
        ),
        ("（笑）『秘密』だよ", "(warai) \"himitsu\" dayo"),
        ("ゐなかのゑかき ゔぉいす", "inakanoekaki voisu"),
        ("ｶﾀｶﾅのﾊﾟﾝ屋さん", "katakananopan'yasan"),
        ("山﨑さんと𠮷田さん", "yama﨑santo 𠮷 tasan"),
        ("時 々 光る 々", "toki hikaru"),
        ("桜〜咲いた…", "sakura〜 saita…"),
        (
            "ねぇ、どこにいるの？ここにいるよ",
            "nee, dokoniiruno? kokoniiruyo",
        ),
        (
            "雨が降っています。でも大丈夫",
            "ame ga futteimasu. demo daijoubu",
        ),
        ("君には分からないでしょう", "kimi niwa wakaranaideshou"),
        ("夢とは何だろう", "yume towa nandarou"),
        ("ここではない何処かへ", "kokodehanai dokoka e"),
        ("一、二、三、ダー！", "ichi,nisan,daa!"),
        ("ぢゃあね、また明日", "jaane, mata ashita"),
        (
            "音楽は止まらない Never stop the music",
            "ongaku wa tomaranai Never stop the music",
        ),
        ("I can't stop loving you", ""),
        ("愛した日々を忘れない", "aishita hibi o wasurenai"),
        ("走って走って転んで", "hashitte hashitte koronde"),
        (
            "きっと僕らは大丈夫だから",
            "kitto bokura wa daijoubu dakara",
        ),
        ("ふゅーじょん　ゎらい", "fyu jon warai"),
        ("抱きしめたい　今すぐに", "dakishimetai imasugu ni"),
    ];

    /// Pieces of lines to build test lines from: every script, the marks that change how kakasi
    /// reads what follows, and the letters romaji pairs up.
    const PARTS: &[&str] = &[
        "君",
        "の",
        " ",
        "々",
        "々々",
        "ー",
        "ラ",
        "a",
        "1",
        "(",
        "「",
        "、",
        "\u{3000}",
        "ｶ",
        "ﾞ",
        "\u{3099}",
        "愛",
        "して",
        "降",
        "っ",
        "は",
        "日",
        "月",
        "が",
        "を",
        "ん",
        "い",
        "ちゃ",
        "ティ",
        "時",
        "人",
        "ゐ",
        "ヴ",
        "ゎ",
        "!",
        "Baby",
        ".",
        "3時",
        "﨑",
        "𠮷",
        "〜",
        "ｰ",
        "は ",
        " 々",
        "へ",
        "では",
        "でしょう",
        "なんて",
        "ね",
        "よ",
        "さ",
    ];

    /// The way [`pieces`] read a line before: every run's suffix read by kakasi, and the whole
    /// line once more.
    fn suffix_pieces(source: &str) -> Option<Vec<Piece>> {
        let runs = runs(source);
        let mut suffixes: Vec<String> = runs
            .iter()
            .map(|(start, _, _)| kakasi::convert(&source[*start..]).hiragana)
            .collect();
        suffixes.push(String::new());

        let mut pieces: Vec<Piece> = Vec::with_capacity(runs.len());
        for (index, (start, end, script)) in runs.iter().enumerate() {
            let take = suffixes[index]
                .chars()
                .count()
                .checked_sub(suffixes[index + 1].chars().count())?;
            let source = source[*start..*end].to_owned();
            let kana: String = suffixes[index].chars().take(take).collect();
            let bound = *script == Script::Kanji && kakasi::convert(&source).hiragana != kana;
            pieces.push(Piece {
                script: *script,
                source,
                kana,
                bound,
            });
        }

        let joined: String = pieces.iter().map(|piece| piece.kana.as_str()).collect();
        if joined != kakasi::convert(source).hiragana {
            return None;
        }
        for index in 0..pieces.len() {
            if let Some(reading) = reading(&pieces, index) {
                pieces[index].kana = reading;
            }
        }
        Some(pieces)
    }

    /// The way [`roman`] read a word before, copying every kana it looked up.
    fn copying_roman(word: &str) -> String {
        if let Some((_, romaji)) = WORDS.iter().find(|(kana, _)| *kana == word) {
            return (*romaji).to_owned();
        }
        if let Some((tail, romaji)) = TAILS.iter().find(|(tail, _)| word.ends_with(*tail)) {
            return format!(
                "{}{romaji}",
                copying_roman(&word[..word.len() - tail.len()])
            );
        }
        let letters: Vec<char> = word.chars().collect();
        let mut romaji = String::with_capacity(word.len());
        let mut index = 0;
        while index < letters.len() {
            match letters[index] {
                'っ' | 'ッ' => {
                    match copying_syllable(&letters, index + 1) {
                        Some(next) if next.starts_with("ch") => romaji.push('t'),
                        Some(next) => {
                            if let Some(letter) = next
                                .chars()
                                .next()
                                .filter(|letter| !matches!(letter, 'a' | 'i' | 'u' | 'e' | 'o'))
                            {
                                romaji.push(letter);
                            }
                        }
                        None => {}
                    }
                    index += 1;
                }
                'ん' | 'ン' => {
                    romaji.push('n');
                    if copying_syllable(&letters, index + 1)
                        .and_then(|next| next.chars().next())
                        .is_some_and(|letter| matches!(letter, 'a' | 'i' | 'u' | 'e' | 'o' | 'y'))
                    {
                        romaji.push('\'');
                    }
                    index += 1;
                }
                'ー' => {
                    if let Some(last) = romaji.chars().last() {
                        romaji.push(last);
                    }
                    index += 1;
                }
                letter => {
                    let pair: String = letters[index..(index + 2).min(letters.len())]
                        .iter()
                        .collect();
                    match HEPBURN.iter().find(|(kana, _)| *kana == pair) {
                        Some((_, sound)) => {
                            romaji.push_str(sound);
                            index += 2;
                        }
                        None => {
                            match HEPBURN.iter().find(|(kana, _)| *kana == letter.to_string()) {
                                Some((_, sound)) => romaji.push_str(sound),
                                None => match MARKS.iter().find(|(mark, _)| *mark == letter) {
                                    Some((_, ascii)) => romaji.push_str(ascii),
                                    None => romaji.push(letter),
                                },
                            }
                            index += 1;
                        }
                    }
                }
            }
        }
        romaji
    }

    fn copying_syllable(letters: &[char], index: usize) -> Option<&'static str> {
        let pair: String = letters
            .get(index..(index + 2).min(letters.len()))?
            .iter()
            .collect();
        let single = letters.get(index)?.to_string();
        HEPBURN
            .iter()
            .find(|(kana, _)| *kana == pair)
            .or_else(|| HEPBURN.iter().find(|(kana, _)| *kana == single))
            .map(|(_, sound)| *sound)
    }

    /// The way [`romanize`] wrote a line before.
    fn suffix_romanize(text: &str) -> String {
        let Some(pieces) = suffix_pieces(text) else {
            let kana = kakasi::convert(text).hiragana;
            return polish(
                &kana
                    .split_whitespace()
                    .map(copying_roman)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        };
        polish(
            &words(&pieces)
                .iter()
                .map(|word| copying_roman(word))
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    /// Lines made of [`PARTS`], picked by a fixed pseudo-random sequence so every run tests the
    /// same lines.
    fn built_lines(count: usize) -> Vec<String> {
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        (0..count)
            .map(|_| {
                let length = 1 + next() as usize % 9;
                (0..length)
                    .map(|_| PARTS[next() as usize % PARTS.len()])
                    .collect()
            })
            .collect()
    }

    #[test]
    fn sung_lines_read_as_they_did() {
        let text = SUNG
            .iter()
            .map(|(line, _)| *line)
            .collect::<Vec<_>>()
            .join("\n");
        let romanized = crate::romanize::plain(&text).expect("the lines are japanese");

        let read: Vec<&str> = romanized.text.lines().collect();
        let expected: Vec<&str> = SUNG.iter().map(|(_, romaji)| *romaji).collect();
        assert_eq!(read, expected);
    }

    #[test]
    fn shared_readings_split_lines_as_reading_every_suffix_did() {
        let mut lines: Vec<String> = SUNG.iter().map(|(line, _)| (*line).to_owned()).collect();
        lines.extend(
            SUNG.windows(2)
                .map(|pair| format!("{} {}", pair[0].0, pair[1].0)),
        );
        lines.extend(built_lines(3000));
        let mut readings = Readings::default();

        for line in &lines {
            assert_eq!(
                pieces(line, &mut readings).ok(),
                suffix_pieces(line),
                "{line:?}"
            );
            assert_eq!(
                romanize(line, &mut readings),
                suffix_romanize(line),
                "{line:?}"
            );
        }
    }

    #[test]
    fn romaji_reads_every_kana_as_the_table_does() {
        let kana: Vec<char> = ('\u{3041}'..='\u{3096}')
            .chain('\u{30a1}'..='\u{30fa}')
            .chain(['ー', 'っ', 'ッ', 'ん', 'ン', '、', 'a'])
            .collect();
        for first in &kana {
            for second in &kana {
                let word: String = [*first, *second, 'ゃ', *first].iter().collect();
                assert_eq!(roman(&word), copying_roman(&word), "{word:?}");
            }
        }
    }

    #[test]
    fn hepburn_names_each_kana_once() {
        assert_eq!(SOUNDS.len(), HEPBURN.len());
        assert!(SOUNDS.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }

    #[test]
    fn an_iteration_mark_ties_what_follows_to_the_text_before_only_near_its_start() {
        assert!(untethered("君の声"));
        assert!(untethered("人々"));
        assert!(untethered("あ人々々"));
        assert!(!untethered("々"));
        assert!(!untethered("人々々"));
        assert!(untethered("君 人々々々"));
        assert!(!untethered("君人々々々"));
    }
}
