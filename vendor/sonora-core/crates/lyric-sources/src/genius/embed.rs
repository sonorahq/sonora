//! Reading a sheet out of the script Genius gives sites to embed a song. The script writes its
//! markup through `JSON.parse('…')`, a JSON string inside a single-quoted JavaScript literal, and
//! the lyrics are the `rg_embed_body` element of that markup.

/// The call whose argument holds the embed markup.
const PAYLOAD: &str = "JSON.parse('";
const BODY: &str = "class=\"rg_embed_body\"";

/// The sheet an embed script carries, one sung line per line and a blank line between stanzas.
/// `None` when the script holds no embed markup or the markup no lyrics.
pub(super) fn lyrics(script: &str) -> Option<String> {
    let markup = markup(script)?;
    let text = text(body(&markup)?);
    (!text.is_empty()).then_some(text)
}

/// The markup the script writes: the literal handed to `JSON.parse`, read as JavaScript and then
/// decoded as the JSON string it spells.
fn markup(script: &str) -> Option<String> {
    let start = script.find(PAYLOAD)? + PAYLOAD.len();
    let mut json = String::new();
    let mut chars = script[start..].chars();
    loop {
        match chars.next()? {
            '\'' => break,
            '\\' => json.push(match chars.next()? {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'v' => '\u{b}',
                '0' => '\0',
                'x' => hex(&mut chars, 2)?,
                'u' => hex(&mut chars, 4)?,
                other => other,
            }),
            letter => json.push(letter),
        }
    }
    serde_json::from_str(&json).ok()
}

/// The inner markup of the `rg_embed_body` element, up to the `</div>` that closes it.
fn body(markup: &str) -> Option<&str> {
    let class = markup.find(BODY)?;
    let start = class + markup[class..].find('>')? + 1;
    let mut depth = 1;
    let mut at = start;
    while let Some(offset) = markup[at..].find('<') {
        let lt = at + offset;
        let tag = &markup[lt + 1..];
        if tag.starts_with("/div") {
            depth -= 1;
            if depth == 0 {
                return Some(&markup[start..lt]);
            }
        } else if tag.starts_with("div") {
            depth += 1;
        }
        at = lt + 1;
    }
    None
}

/// The plain text of the sheet markup. Tags are dropped, `<br>` breaks a line, a closing `</p>`
/// ends a stanza, and source whitespace collapses the way a browser collapses it.
fn text(body: &str) -> String {
    let mut flat = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(lt) = rest.find('<') {
        words(&mut flat, &rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim_start();
        let closing = tag.starts_with('/');
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or_default();
        match (closing, name.to_ascii_lowercase().as_str()) {
            (false, "br") => flat.push('\n'),
            (true, "p") => flat.push_str("\n\n"),
            _ => {}
        }
        rest = &rest[lt + gt + 1..];
    }
    words(&mut flat, rest);

    let mut sheet = String::with_capacity(flat.len());
    let mut blank = true;
    for line in flat.lines().map(str::trim) {
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !sheet.is_empty() {
            sheet.push_str(if blank { "\n\n" } else { "\n" });
        }
        sheet.push_str(line);
        blank = false;
    }
    sheet
}

/// Appends a run of text between tags with its whitespace collapsed to single spaces and its
/// character references decoded.
fn words(out: &mut String, raw: &str) {
    let mut space = false;
    let mut run = String::with_capacity(raw.len());
    for letter in raw.chars() {
        match letter.is_ascii_whitespace() {
            true => space = true,
            false => {
                if space {
                    run.push(' ');
                    space = false;
                }
                run.push(letter);
            }
        }
    }
    if space {
        run.push(' ');
    }
    out.push_str(&decode_entities(&run));
}

/// The character a JavaScript `\x` or `\u` escape names, read from its `digits` hex digits.
fn hex(chars: &mut std::str::Chars, digits: usize) -> Option<char> {
    let code: String = chars.take(digits).collect();
    char::from_u32(u32::from_str_radix(&code, 16).ok()?)
}

/// How far past an `&` a character reference may reach. Named references are short and a numeric
/// reference is a handful of digits however many leading zeroes it pads itself with.
const REFERENCE_REACH: usize = 32;

/// Decodes the HTML entities a lyrics sheet uses: the usual named ones and every numeric
/// reference, leading zeroes included. Unknown references are left as written.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        // bound the look for `;` so a stray `&` never scans the rest of a long sheet
        let end = after
            .as_bytes()
            .iter()
            .take(REFERENCE_REACH)
            .position(|byte| *byte == b';');
        let Some(end) = end else {
            out.push('&');
            rest = after;
            continue;
        };
        match decode_reference(&after[..end]) {
            Some(letter) => {
                out.push(letter);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The character a single reference body names: one of the named entities a lyrics sheet uses,
/// or a decimal or hexadecimal numeric reference.
fn decode_reference(entity: &str) -> Option<char> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => number.parse::<u32>().ok(),
        }?;
        return char::from_u32(code);
    }
    Some(match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "hellip" => '\u{2026}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed copy of a real embed script, escaped the way Genius escapes it: `\\`, `\"`,
    /// `\/` and `\'` in the JavaScript literal, raw newlines after every `<br>` in the markup.
    const SCRIPT: &str = r#"if (document.getElementById('rg_embed_link_1063')) {
  document.write('<link rel="stylesheet" media="screen" href="https://assets.genius.com/embedded_song.css" />')
  document.write(JSON.parse('\"\\n  <div class=\\\"rg_embed music\\\" id=\\\"rg_embed_1063\\\">\\n    <div class=\\\"rg_embed_header\\\">\\n  <a class=\\\"rg_embed_logo\\\" href=\\\"https://genius.com/Queen-bohemian-rhapsody-lyrics\\\">Powered by Genius<\/a>\\n<\/div>\\n\\n    <div class=\\\"rg_embed_body\\\">\\n  <p><a href=\\\"https://genius.com/19351006/Queen-bohemian-rhapsody/Intro\\\" data-id=\\\"19351006\\\">[Intro]<\/a><br>\\nIs this the real life?<br>\\n<a href=\\\"https://genius.com/1/x\\\">Is this just fantasy?<br>\\nDon\'t stop me now &amp; I&#39;m having   a <i>good<\/i> time<\/a><br>\\n<br>\\n[Outro]<br>\\nAny way the wind blows<\/p>\\n\\n\\n<\/div>\\n\\n    <div class=\\\"rg_embed_footer\\\">\\n  <a href=\\\"https://genius.com/Queen-bohemian-rhapsody-lyrics\\\">\\n    <div class=\\\"song_title\\\">Bohemian Rhapsody<\/div>\\n    Queen\\n<\/a><\/div>\\n\\n  <\/div>\\n<iframe src=\\\"//genius.com/songs/1063/embed_analytics\\\"><\/iframe>\"'))
  document.write('<script src="https://assets.genius.com/embedded_song.js" async="async"></script>')
}
"#;

    #[test]
    fn reads_the_sheet_without_the_header_or_the_footer() {
        assert_eq!(
            lyrics(SCRIPT).expect("the embed has lyrics"),
            "[Intro]\nIs this the real life?\nIs this just fantasy?\nDon't stop me now & I'm having a good time\n\n[Outro]\nAny way the wind blows"
        );
    }

    #[test]
    fn javascript_escapes_decode_before_the_json_string() {
        let script = r#"document.write(JSON.parse('\"<div class=\\\"rg_embed_body\\\">caf\xe9 \u00e9 \\u00e9<\/div>\"'))"#;
        assert_eq!(lyrics(script).expect("the embed has lyrics"), "café é é");
    }

    #[test]
    fn a_script_without_a_sheet_has_no_lyrics() {
        assert!(lyrics("document.write('<p>nothing</p>')").is_none());
        assert!(
            lyrics(r#"document.write(JSON.parse('\"<div class=\\\"rg_embed_body\\\"> <p></p> <\/div>\"'))"#)
                .is_none()
        );
        // a literal cut short never yields half a sheet
        assert!(
            lyrics(r#"document.write(JSON.parse('\"<div class=\\\"rg_embed_body\\\">Real"#)
                .is_none()
        );
    }

    #[test]
    fn numeric_entities_decode_even_with_leading_zeroes_and_unknown_ones_stay() {
        assert_eq!(
            decode_entities("caf&#233; &#0000000000065; &#x1F600; &bogus; &amp"),
            "café A 😀 &bogus; &amp"
        );
    }
}
