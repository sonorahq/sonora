use std::borrow::Cow;
use std::ops::Range;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// The unreserved characters of RFC 3986, the only ones a url carries as they are.
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The longest reference `unescape` looks for, `&#x10FFFF;` included, so a stray `&` in a
/// title costs no more than a short scan.
const LONGEST_ENTITY: usize = 10;

/// Percent-encodes a value for one path segment or one query value, the way
/// `encodeURIComponent` does. Every runtime value pasted into a url goes through here, since
/// usernames, queries and even provider ids may carry `/`, `&`, spaces or non-ASCII letters.
pub fn component(value: &str) -> String {
    utf8_percent_encode(value, UNRESERVED).to_string()
}

/// Decodes the HTML character references some catalogs store in plain-text fields, such as
/// `J&#039;ai` or `Body &amp; Soul`. Numeric references and the common named ones are
/// decoded, and anything else, a lone `&` included, is kept as written.
pub fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        decoded.push_str(&rest[..start]);
        rest = &rest[start..];
        let reference = rest
            .char_indices()
            .take(LONGEST_ENTITY + 1)
            .find(|&(_, character)| character == ';')
            .and_then(|(end, _)| Some((character(&rest[1..end])?, end)));
        match reference {
            Some((character, end)) => {
                decoded.push(character);
                rest = &rest[end + 1..];
            }
            None => {
                decoded.push('&');
                rest = &rest[1..];
            }
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// The character a reference names, given what sits between its `&` and `;`.
fn character(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|&character| character != '\0');
    }
    Some(match name {
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "lt" => '<',
        "gt" => '>',
        "nbsp" => '\u{a0}',
        _ => return None,
    })
}

/// Editorial markup as plain text, with the byte ranges of the text that was in `<i>` italics.
/// Keeps paragraph boundaries and decodes entities after tags so escaped text stays literal.
pub fn editorial_marked(text: &str) -> (String, Vec<Range<usize>>) {
    let mut plain = String::with_capacity(text.len());
    let mut italics = Vec::new();
    let mut italic = None;
    let mut start = None;
    let mut quote = None;
    let mut kept = 0;
    let flush = |plain: &mut String, kept: usize, open: usize| {
        plain.push_str(&unescape(&text[kept..open]));
    };
    for (at, ch) in text.char_indices() {
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            }
            continue;
        }
        match ch {
            '<' => start = Some(at),
            '"' | '\'' if start.is_some() => quote = Some(ch),
            '>' => {
                let Some(open) = start.take() else { continue };
                let tag = &text[open + 1..at];
                let closing = tag.starts_with('/');
                let tag = tag.strip_prefix('/').unwrap_or(tag);
                let name = tag
                    .split_once(char::is_whitespace)
                    .map_or(tag, |(name, _)| name);
                let name = name.strip_suffix('/').unwrap_or(name);
                let lower = name.to_ascii_lowercase();
                let block = match lower.as_str() {
                    "i" => {
                        flush(&mut plain, kept, open);
                        kept = at + 1;
                        match closing {
                            true => {
                                if let Some(start) = italic.take()
                                    && start < plain.len()
                                {
                                    italics.push(start..plain.len());
                                }
                            }
                            false => italic = Some(plain.len()),
                        }
                        continue;
                    }
                    "br" | "p" | "li" | "div" | "ul" | "ol" | "blockquote" | "hr" | "h1" | "h2"
                    | "h3" | "h4" | "h5" | "h6" => true,
                    "a" | "span" | "b" | "strong" | "em" | "u" | "s" | "small" | "sub" | "sup"
                    | "code" | "img" => false,
                    _ => continue,
                };
                flush(&mut plain, kept, open);
                if block && !plain.ends_with('\n') {
                    plain.push('\n');
                }
                kept = at + 1;
            }
            _ => {}
        }
    }
    flush(&mut plain, kept, text.len());
    let trimmed = plain.trim();
    if trimmed.len() != plain.len() {
        let from = plain.len() - plain.trim_start().len();
        let to = from + trimmed.len();
        let ranges = italics
            .into_iter()
            .filter_map(|range| {
                let start = range.start.max(from);
                let end = range.end.min(to);
                (start < end).then(|| (start - from)..(end - from))
            })
            .collect();
        return (trimmed.to_owned(), ranges);
    }
    (plain, italics)
}

/// Editorial markup as plain text, with paragraph boundaries as newlines and entities decoded.
pub fn editorial_text(text: &str) -> String {
    editorial_marked(text).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_editorial_tags_are_removed_and_quotes_protect_angle_brackets() {
        let input =
            r#"<a title="x>y" href='a>b'>text</a><BR/>Compare x<y and z>w <bigger> &lt;b&gt;"#;
        assert_eq!(
            editorial_text(input),
            "text\nCompare x<y and z>w <bigger> <b>"
        );
        assert_eq!(
            editorial_text("<<<b>text</b> <unfinished"),
            "<<text <unfinished"
        );
    }

    #[test]
    fn italic_ranges_follow_decoded_and_trimmed_text() {
        let (text, italics) = editorial_marked("<p>  Intro &amp; <i>Body &amp; more</i></p>");
        assert_eq!(text, "Intro & Body & more");
        assert_eq!(&text[italics[0].clone()], "Body & more");
    }
}
