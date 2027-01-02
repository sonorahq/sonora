//! Byte ranges of an HTTP `Range` header, RFC 9110 §14.1, for one file of `len` bytes.
//!
//! A header that is malformed, another unit or asks for several ranges at once is ignored (the
//! caller sends the whole file, as the RFC allows), so the client sees plain 200 responses. Only
//! a single range that starts past the end is unsatisfiable and earns a 416.

/// The part of the file a request asked for.
#[derive(Debug, PartialEq, Eq)]
pub enum Range {
    /// No usable range header: the whole file, 200.
    Full,
    /// `start..=end`, both inclusive and within `len`, 206.
    Partial { start: u64, end: u64 },
    /// A range that starts at or past the end of the file, 416.
    Unsatisfiable,
}

/// Reads `header` against a file of `len` bytes.
pub fn parse(header: Option<&str>, len: u64) -> Range {
    let Some(header) = header else {
        return Range::Full;
    };
    let Some(spec) = header.trim().strip_prefix("bytes=") else {
        return Range::Full;
    };
    if spec.contains(',') {
        return Range::Full;
    }
    let Some((from, to)) = spec.split_once('-') else {
        return Range::Full;
    };
    let from = from.trim();
    let to = to.trim();

    if from.is_empty() {
        // A suffix range: the last `to` bytes of the file.
        let Ok(wanted) = to.parse::<u64>() else {
            return Range::Full;
        };
        if wanted == 0 || len == 0 {
            return Range::Unsatisfiable;
        }
        return Range::Partial {
            start: len.saturating_sub(wanted),
            end: len - 1,
        };
    }

    let Ok(start) = from.parse::<u64>() else {
        return Range::Full;
    };
    if start >= len {
        return Range::Unsatisfiable;
    }
    let end = match to.is_empty() {
        true => len - 1,
        false => match to.parse::<u64>() {
            Ok(end) if end >= start => end.min(len - 1),
            Ok(_) => return Range::Full,
            Err(_) => return Range::Full,
        },
    };
    Range::Partial { start, end }
}

#[cfg(test)]
mod tests {
    use super::{Range, parse};

    #[test]
    fn absent_is_full() {
        assert_eq!(parse(None, 100), Range::Full);
    }

    #[test]
    fn probe_range_is_two_bytes() {
        assert_eq!(
            parse(Some("bytes=0-1"), 100),
            Range::Partial { start: 0, end: 1 }
        );
    }

    #[test]
    fn open_ended_and_clamped() {
        assert_eq!(
            parse(Some("bytes=10-"), 100),
            Range::Partial { start: 10, end: 99 }
        );
        assert_eq!(
            parse(Some("bytes=90-500"), 100),
            Range::Partial { start: 90, end: 99 }
        );
    }

    #[test]
    fn suffix_range_takes_the_tail() {
        assert_eq!(
            parse(Some("bytes=-5"), 100),
            Range::Partial { start: 95, end: 99 }
        );
        assert_eq!(
            parse(Some("bytes=-500"), 100),
            Range::Partial { start: 0, end: 99 }
        );
        assert_eq!(parse(Some("bytes=-0"), 100), Range::Unsatisfiable);
    }

    #[test]
    fn past_the_end_is_unsatisfiable() {
        assert_eq!(parse(Some("bytes=100-"), 100), Range::Unsatisfiable);
        assert_eq!(parse(Some("bytes=100-200"), 100), Range::Unsatisfiable);
        assert_eq!(parse(Some("bytes=0-1"), 0), Range::Unsatisfiable);
    }

    #[test]
    fn malformed_and_multiple_are_ignored() {
        assert_eq!(parse(Some("items=0-1"), 100), Range::Full);
        assert_eq!(parse(Some("bytes=0-1,5-6"), 100), Range::Full);
        assert_eq!(parse(Some("bytes=9-2"), 100), Range::Full);
        assert_eq!(parse(Some("bytes=a-b"), 100), Range::Full);
        assert_eq!(parse(Some("bytes="), 100), Range::Full);
    }
}
