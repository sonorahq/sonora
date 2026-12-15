//! Match highlighted passages against the original words, independently of timing,
//! romanization, wrapping and the source's choice of line breaks.

use std::collections::HashMap;
use std::sync::Arc;

use music::{Annotation, Lyrics};

/// Explanations by original line number, shared across every line of a passage.
pub type Explanations = HashMap<usize, Vec<Arc<Annotation>>>;

/// Find whole words across line breaks. A repeated chorus can have the same explanation
/// several times and one line can contain several separately annotated phrases.
pub fn align(sheet: &Lyrics, notes: &[Arc<Annotation>]) -> Explanations {
    match sheet {
        Lyrics::Plain { text, .. } => passages(text.lines(), notes),
        Lyrics::Synced { lines } => passages(lines.iter().map(|line| line.text.as_str()), notes),
    }
}

fn passages<'a>(lines: impl Iterator<Item = &'a str>, notes: &[Arc<Annotation>]) -> Explanations {
    let mut matched = Explanations::new();
    if notes.is_empty() {
        return matched;
    }
    let mut words = Vec::new();
    let mut rows = Vec::new();
    for (index, line) in lines.enumerate() {
        words.extend(lyric_words(line));
        rows.resize(words.len(), index);
    }

    for note in notes {
        let mut find = |passage: &str| {
            let phrase: Vec<_> = passage.lines().flat_map(lyric_words).collect();
            if phrase.is_empty() {
                return false;
            }
            let mut found = false;
            for (start, candidate) in words.windows(phrase.len()).enumerate() {
                if candidate != phrase {
                    continue;
                }
                found = true;
                for &index in &rows[start..start + phrase.len()] {
                    let row = matched.entry(index).or_default();
                    if row.last().is_none_or(|last| !Arc::ptr_eq(last, note)) {
                        row.push(note.clone());
                    }
                }
            }
            found
        };
        // A synced sheet may have moved the bracketed parts into backing vocals.
        if !find(&note.fragment) && note.fragment.contains(['(', '（']) {
            find(&crate::lrc::lead_words(&note.fragment));
        }
    }
    matched
}

/// Section headings can carry a singer's name and a verse number on Genius.
fn lyric_words(line: &str) -> impl Iterator<Item = String> {
    let line = line.trim();
    let heading = line.starts_with('[') && line.ends_with(']');
    crate::shape::words(if heading { "" } else { line })
}

#[cfg(test)]
mod tests {
    use music::{LyricsLine, Voice};

    use super::*;

    fn note(fragment: &str) -> Arc<Annotation> {
        Arc::new(Annotation {
            fragment: fragment.into(),
            body: "Meaning".into(),
            url: String::new(),
        })
    }

    #[test]
    fn connects_different_line_breaks_and_repeated_sections_without_marking_gaps() {
        let sheet = crate::plain("We're here,\n\nagain!\n[Chorus]\nWere here again");
        let notes = [note("[Chorus]\nWe’re HERE again"), note("here")];
        let rows = align(&sheet, &notes);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[&0].len(), 2);
        assert!(Arc::ptr_eq(&rows[&2][0], &notes[0]));
        assert_eq!(rows[&4].len(), 2);
    }

    #[test]
    fn finds_a_passage_after_the_sheet_moves_backing_vocals_out_of_the_lead() {
        let sheet = Lyrics::Synced {
            lines: crate::lrc::parse("[00:01.00]Carry me (hey)\n[00:02.00]Across the sea").into(),
        };
        let rows = align(&sheet, &[note("Carry me (hey)\nAcross the sea")]);
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn keeps_phrase_boundaries_and_original_synced_line_numbers() {
        let sheet = Lyrics::Synced {
            lines: ["chart", "artistic", "Art, art", "夜の海"]
                .map(|text| LyricsLine {
                    text: text.into(),
                    voice: Voice::Lead,
                    ..Default::default()
                })
                .into(),
        };
        let rows = align(&sheet, &[note("art"), note("夜の海"), note("...")]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[&2].len(), 1);
        assert_eq!(rows[&3][0].fragment, "夜の海");
    }
}
