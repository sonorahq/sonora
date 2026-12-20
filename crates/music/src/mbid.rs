//! MusicBrainz recording identifiers, validated into canonical lowercase UUID form.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A MusicBrainz recording ID, validated and kept in its canonical lowercase UUID form
/// (`8-4-4-4-12` ASCII hex digits).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RecordingMbid(String);

impl RecordingMbid {
    /// Reads a MusicBrainz recording ID from `text`, returning `None` when it is not a
    /// non-nil canonical hyphenated UUID.
    pub fn read(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let bytes = trimmed.as_bytes();
        if bytes.len() != 36 {
            return None;
        }
        let mut nonzero = false;
        for (index, &byte) in bytes.iter().enumerate() {
            if matches!(index, 8 | 13 | 18 | 23) {
                if byte != b'-' {
                    return None;
                }
            } else {
                if !byte.is_ascii_hexdigit() {
                    return None;
                }
                if byte != b'0' {
                    nonzero = true;
                }
            }
        }
        nonzero.then(|| Self(trimmed.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RecordingMbid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for RecordingMbid {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::read(&text).ok_or(text)
    }
}

impl From<RecordingMbid> for String {
    fn from(mbid: RecordingMbid) -> Self {
        mbid.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_mbid_validates_and_normalizes_canonical_uuids() {
        let expected = RecordingMbid::read("cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2").unwrap();
        assert_eq!(expected.as_str(), "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2");
        assert_eq!(
            RecordingMbid::read("  CDD18D7D-5FC1-4EB1-A74E-0B4C7DB31CA2 \n"),
            Some(expected)
        );
        assert!(RecordingMbid::read("11111111-2222-3333-4444-555555555555").is_some());

        for invalid in [
            "",
            "   ",
            "not-a-uuid",
            "00000000-0000-0000-0000-000000000000",
            "cdd18d7d5fc14eb1a74e0b4c7db31ca2",
            "{cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2}",
            "urn:uuid:cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2",
            "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca",
            "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca20",
            "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31cag",
            "cdd18d7d_5fc1_4eb1_a74e_0b4c7db31ca2",
            "cdd18d7-d5fc1-4eb1-a74e-0b4c7db31ca2",
        ] {
            assert_eq!(RecordingMbid::read(invalid), None, "{invalid:?}");
        }
    }
}
