//! What a song's uploader wrote about it: the web addresses in it and the moments of the song it
//! names, which a listener can press.

use std::ops::Range;
use std::time::Duration;

/// What an address on the web starts with, the only kinds a description opens.
const SCHEMES: [&str; 2] = ["https://", "http://"];

/// Something in a description the listener can press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// A web address, which opens in the browser.
    Link(String),
    /// A moment of the song, which plays from there.
    Moment(Duration),
}

/// Where `text` holds something to press: every web address, and with `length`, the length of
/// the song, every time written as `m:ss` or `h:mm:ss` that falls within it.
pub fn pressable(text: &str, length: Option<Duration>) -> Vec<(Range<usize>, Pressed)> {
    words(text)
        .filter_map(|(at, word)| {
            // the address starts at the first scheme in the word, whichever that is, so one
            // that carries another address inside it stays whole
            let found = SCHEMES
                .iter()
                .filter_map(|scheme| Some((scheme, word.find(scheme)?)))
                .min_by_key(|(_, start)| *start);
            if let Some((scheme, start)) = found {
                let address = bare(&word[start..]);
                return (address.len() > scheme.len()).then(|| {
                    let from = at + start;
                    (
                        from..from + address.len(),
                        Pressed::Link(address.to_owned()),
                    )
                });
            }
            let time = word.trim_matches(|letter: char| !letter.is_ascii_digit());
            let from = at + word.find(time)?;
            // a time stands alone, in brackets or before punctuation at the most, never as part
            // of a word
            let letters = word
                .chars()
                .filter(|letter| letter.is_alphanumeric())
                .count();
            if letters != time.chars().filter(char::is_ascii_digit).count() {
                return None;
            }
            let moment = moment(time)?;
            (moment < length?).then(|| (from..from + time.len(), Pressed::Moment(moment)))
        })
        .collect()
}

/// The words of `text` with where each starts in it.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut read = 0;
    std::iter::from_fn(move || {
        let rest = &text[read..];
        let start = rest.find(|letter: char| !letter.is_whitespace())?;
        let word = &rest[start..];
        let word = &word[..word.find(char::is_whitespace).unwrap_or(word.len())];
        let at = read + start;
        read = at + word.len();
        Some((at, word))
    })
}

/// The moment `time` names as `m:ss`, `mm:ss` or `h:mm:ss`, or `None` for anything else.
fn moment(time: &str) -> Option<Duration> {
    let parts: Vec<&str> = time.split(':').collect();
    let (first, rest) = parts.split_first()?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !matches!(rest.len(), 1 | 2)
        || !digits(first)
        || first.len() > 2
        || !rest.iter().all(|part| part.len() == 2 && digits(part))
    {
        return None;
    }
    let mut seconds = first.parse::<u64>().ok()?;
    for part in rest {
        let part = part.parse::<u64>().ok()?;
        if part >= 60 {
            return None;
        }
        seconds = seconds * 60 + part;
    }
    Some(Duration::from_secs(seconds))
}

/// An address without what closes a sentence or a bracket around it, which is not part of it.
/// A bracket the address opened itself is.
fn bare(mut address: &str) -> &str {
    // how many brackets the address closes without having opened them, counted once since a
    // description can end in thousands of them
    let unopened = |open: char, close: char| {
        let closed = address.matches(close).count();
        closed.saturating_sub(address.matches(open).count())
    };
    let (mut round, mut square) = (unopened('(', ')'), unopened('[', ']'));
    while let Some(last) = address.chars().next_back() {
        let unopened = match last {
            ')' => Some(&mut round),
            ']' => Some(&mut square),
            _ => None,
        };
        let closes = match unopened {
            Some(left) if *left > 0 => {
                *left -= 1;
                true
            }
            Some(_) => false,
            None => matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\''),
        };
        if !closes {
            break;
        }
        address = &address[..address.len() - last.len_utf8()];
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_moments_within_the_song_are_pressable() {
        let text = "Intro (0:00), drop at 1:23. Buy: https://example.com/a?b=1). 9:99 and 7:00";
        // a bracket the address opened itself stays part of it
        assert_eq!(
            bare("https://example.com/a_(live)."),
            "https://example.com/a_(live)"
        );
        let found = pressable(text, Some(Duration::from_secs(240)));
        let pressed: Vec<(&str, Pressed)> = found
            .into_iter()
            .map(|(range, pressed)| (&text[range], pressed))
            .collect();
        assert_eq!(
            pressed,
            [
                ("0:00", Pressed::Moment(Duration::ZERO)),
                ("1:23", Pressed::Moment(Duration::from_secs(83))),
                (
                    "https://example.com/a?b=1",
                    Pressed::Link("https://example.com/a?b=1".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn an_address_that_carries_another_stays_whole() {
        let text = "http://example.com/?next=https://example.org/a";
        let found = pressable(text, None);
        assert_eq!(found, [(0..text.len(), Pressed::Link(text.to_owned()))]);
    }

    #[test]
    fn a_time_is_only_a_moment_where_the_song_plays_from_one() {
        assert!(pressable("at 1:23", None).is_empty());
        assert!(pressable("v1:23 and 12:30pm", Some(Duration::from_secs(3600))).is_empty());
    }
}
