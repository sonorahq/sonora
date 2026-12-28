//! What two providers that read HLS media playlists share: the attribute list of a tag.
//!
//! A tag such as `#EXT-X-KEY` carries `NAME=VALUE` pairs, and a quoted value may hold commas,
//! as a `data:` uri does, which is why splitting on commas alone is wrong.

/// The `NAME=VALUE` pairs of an HLS tag, with quoted values unwrapped. A comma inside quotes
/// belongs to the value.
pub fn attributes(line: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let Some((name, tail)) = rest.split_once('=') else {
            break;
        };
        let (value, tail) = match tail.strip_prefix('"') {
            Some(quoted) => match quoted.split_once('"') {
                Some((value, tail)) => (value, tail.strip_prefix(',').unwrap_or(tail)),
                None => (quoted, ""),
            },
            None => match tail.split_once(',') {
                Some((value, tail)) => (value, tail),
                None => (tail, ""),
            },
        };
        found.push((name.trim().to_owned(), value.to_owned()));
        rest = tail;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_value_keeps_its_commas() {
        let read = attributes(r#"METHOD=SAMPLE-AES-CTR,URI="data:text/plain;base64,AA==",N=1"#);
        assert_eq!(
            read,
            vec![
                ("METHOD".to_owned(), "SAMPLE-AES-CTR".to_owned()),
                ("URI".to_owned(), "data:text/plain;base64,AA==".to_owned()),
                ("N".to_owned(), "1".to_owned()),
            ]
        );
    }
}
