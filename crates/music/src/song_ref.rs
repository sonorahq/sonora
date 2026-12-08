//! A song described well enough for another listener to find it on their own provider: what it
//! is called, who made it, how long it runs and its ISRC, with the sender's own copy beside it.
//! It is what a shared song carries between apps, so it holds nothing that only makes sense
//! inside one account, such as a cover link signed for it.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Track;

/// The International Standard Recording Code of a recording, read once into its plain form of
/// twelve uppercase letters and digits. Providers write it with or without hyphens and in either
/// case, and only this form is compared.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Isrc(String);

/// A song another listener can look up on their provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SongRef {
    /// The full title, as the sender's provider names it, version included.
    pub title: String,
    /// The song's artists, one name each, main artist first.
    pub artists: Vec<String>,
    /// The album, empty when the provider does not say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub album: String,
    /// Zero when the provider does not say.
    #[serde(default, with = "millis")]
    pub duration: Duration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isrc: Option<Isrc>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    /// The sender's own copy, which a listener on the same service plays as is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<SongOrigin>,
}

/// A song as a public streaming service knows it. Only a service whose ids mean the same for
/// every account goes here, never a server of the sender's own, whose ids nobody else can play.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongOrigin {
    /// The provider's kind, as [`crate::MusicProvider::kind`] names it.
    pub provider: String,
    /// The provider's own id for the song.
    pub id: String,
}

impl Isrc {
    /// The code `text` spells, or `None` when it is no ISRC: two letters for the country, three
    /// letters or digits for the registrant, then seven digits for the year and recording.
    pub fn read(text: &str) -> Option<Self> {
        let plain: String = text
            .chars()
            .filter(|letter| !matches!(letter, '-' | ' '))
            .map(|letter| letter.to_ascii_uppercase())
            .collect();
        let bytes = plain.as_bytes();
        let well_formed = bytes.len() == 12
            && bytes[..2].iter().all(u8::is_ascii_uppercase)
            && bytes[2..5]
                .iter()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            && bytes[5..].iter().all(u8::is_ascii_digit);
        well_formed.then_some(Self(plain))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Isrc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Isrc {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::read(&text).ok_or(text)
    }
}

impl From<Isrc> for String {
    fn from(isrc: Isrc) -> Self {
        isrc.0
    }
}

impl SongRef {
    /// The song `track` is, with no origin, or `None` for a station or a track with no title,
    /// which no other provider could find. A file of the music folder is described like any
    /// other song, so a listener who has it nowhere else can still find it on their provider.
    pub fn of(track: &Track) -> Option<Self> {
        if track.id.as_ref().is_some_and(|id| id.is_station()) || track.name.trim().is_empty() {
            return None;
        }
        let mut artists: Vec<String> = track
            .artist_refs
            .iter()
            .map(|artist| artist.name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        if artists.is_empty() && !track.artists.trim().is_empty() {
            artists.push(track.artists.trim().to_owned());
        }
        Some(Self {
            title: track.name.clone(),
            artists,
            album: track.album.trim().to_owned(),
            duration: track.duration,
            isrc: track.meta.isrc.as_deref().and_then(Isrc::read),
            explicit: track.explicit,
            origin: None,
        })
    }

    /// Names the sender's own copy on `provider`, a public service's kind, when the track was
    /// that service's song. The caller only says so for a service whose ids every account shares.
    pub fn on(mut self, provider: &str, track: &Track) -> Self {
        self.origin = track
            .id
            .as_ref()
            .and_then(|id| id.provider())
            .filter(|id| !id.is_empty())
            .map(|id| SongOrigin {
                provider: provider.to_owned(),
                id: id.to_owned(),
            });
        self
    }

    /// The main artist, or an empty name when none is known.
    pub fn artist(&self) -> &str {
        self.artists.first().map(String::as_str).unwrap_or_default()
    }
}

/// A duration kept as whole milliseconds, the way any client reads it back.
mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArtistRef, TrackId, TrackMeta};

    #[test]
    fn isrc_reads_any_spelling_into_one_form() {
        let plain = Isrc::read("GBAAP0300011").unwrap();
        assert_eq!(Isrc::read("gb-aap-03-00011"), Some(plain.clone()));
        assert_eq!(Isrc::read(" GB AAP 03 00011 "), Some(plain));
        assert_eq!(Isrc::read("GBAAP030001"), None);
        assert_eq!(Isrc::read("12AAP0300011"), None);
        assert_eq!(Isrc::read("GBAAP03000AA"), None);
    }

    #[test]
    fn a_malformed_isrc_on_the_wire_fails_the_song() {
        let wire = r#"{"title":"x","artists":[],"isrc":"nonsense"}"#;
        assert!(serde_json::from_str::<SongRef>(wire).is_err());
    }

    #[test]
    fn origin_is_only_a_provider_song() {
        let song = Track {
            id: Some(TrackId::Local("/music/a.flac".into())),
            name: "Blue Monday".into(),
            ..Track::default()
        };
        let shared = SongRef::of(&song).unwrap().on("spotify", &song);
        assert_eq!(shared.origin, None);

        let station = Track {
            id: Some(TrackId::Station("https://stream".into())),
            name: "Radio".into(),
            ..Track::default()
        };
        assert_eq!(SongRef::of(&station), None);
    }

    #[test]
    fn round_trips_through_its_wire_form() {
        let track = Track {
            id: Some(TrackId::Provider("4uLU6hMCjMI75M1A2tKUQC".into())),
            name: "Blue Monday".into(),
            artist_refs: vec![
                ArtistRef {
                    name: "New Order".into(),
                    ..ArtistRef::default()
                },
                ArtistRef {
                    name: "Arthur Baker".into(),
                    ..ArtistRef::default()
                },
            ]
            .into(),
            album: "Power, Corruption & Lies".into(),
            duration: Duration::from_millis(447_500),
            meta: TrackMeta {
                isrc: Some("gb-aap-03-00011".into()),
                ..TrackMeta::default()
            }
            .into(),
            ..Track::default()
        };
        let shared = SongRef::of(&track).unwrap().on("spotify", &track);
        let wire = serde_json::to_string(&shared).unwrap();
        assert_eq!(
            wire,
            r#"{"title":"Blue Monday","artists":["New Order","Arthur Baker"],"album":"Power, Corruption & Lies","duration":447500,"isrc":"GBAAP0300011","origin":{"provider":"spotify","id":"4uLU6hMCjMI75M1A2tKUQC"}}"#
        );
        assert_eq!(serde_json::from_str::<SongRef>(&wire).unwrap(), shared);
    }
}
