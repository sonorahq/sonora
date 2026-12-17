use std::ops::Range;

use unicode_normalization::{UnicodeNormalization as _, char::is_combining_mark};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::japanese::{kana, kanji};

/// Finds the first occurrence of a query and returns its UTF-8 byte range in the original excerpt.
/// Folds case, Latin accents and punctuation, and ignores spaces between Japanese syllables.
pub fn excerpt_match(excerpt: &str, query: &str) -> Option<Range<usize>> {
    let (query, _) = fold(query);
    if query.is_empty() {
        return None;
    }
    let (excerpt, origins) = fold(excerpt);
    let start = excerpt.find(&query)?;
    Some(origins[start].start..origins[start + query.len() - 1].end)
}

/// Maps each byte of the folded text to the original grapheme it came from.
fn fold(text: &str) -> (String, Vec<Range<usize>>) {
    let mut folded = String::new();
    let mut origins = Vec::new();
    let mut gap = None;
    let mut previous = None;

    for (start, grapheme) in text.grapheme_indices(true) {
        let origin = start..start + grapheme.len();
        if matches!(grapheme, "'" | "’" | "ʼ") {
            continue;
        }
        let Some(base) = grapheme
            .nfd()
            .next()
            .filter(|letter| letter.is_alphanumeric())
        else {
            gap.get_or_insert(origin);
            continue;
        };
        let japanese = kana(base) || kanji(base) || base == 'ー';
        if let Some(gap) = gap.take()
            && previous.is_some_and(|previous| !(previous && japanese))
        {
            folded.push(' ');
            origins.push(gap);
        }
        previous = Some(japanese);

        for letter in grapheme
            .nfd()
            .filter(|&letter| !base.is_ascii_alphabetic() || !is_combining_mark(letter))
            .nfc()
            .flat_map(char::to_lowercase)
        {
            folded.push(letter);
            origins.extend(std::iter::repeat_n(origin.clone(), letter.len_utf8()));
        }
    }
    (folded, origins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_lyrics_excerpts_and_maps_back_to_original_text() {
        for (excerpt, query, expected) in [
            (
                "I see a little sillouette of a man…",
                "beelzebub has a devil put aside",
                None,
            ),
            (
                "… No me importa lo que de mí se diga, ¡sigue!",
                "No me importa lo que de mí se diga",
                Some("No me importa lo que de mí se diga"),
            ),
            (
                "…ほ と ばしる 熱 い パ ト ス で…",
                "ほとばしる熱いパトスで",
                Some("ほ と ばしる 熱 い パ ト ス で"),
            ),
            ("¡Qué, CORAZÓN!", "qué corazón", Some("Qué, CORAZÓN")),
            ("a café…", "CAFÉ", Some("café")),
            ("I don’t know", "dont know", Some("don’t know")),
            ("an other", "another", None),
            ("ば", "は", None),
            ("… ya ves", "¿…?", None),
        ] {
            let matched = excerpt_match(excerpt, query).map(|range| &excerpt[range]);
            assert_eq!(matched, expected, "{query:?} in {excerpt:?}");
        }
    }
}
