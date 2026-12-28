//! What a track's id names: a song the signed-in provider keeps, a file of the music folder, or
//! an internet radio station. Inside the app a track id is always this type, and only storage,
//! Sonora Sessions and JSON see its text form.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::{LOCAL_TRACK_PREFIX, STATION_PREFIX, stations};

/// The id of a track, read once from its text form. The text of a provider's id is opaque and
/// kept as it came, so only the ids Sonora makes itself carry a prefix to tell them apart.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TrackId {
    /// A song of the signed-in provider, by the provider's own id.
    Provider(String),
    /// A file of the music folder.
    Local(PathBuf),
    /// An internet radio station, by the address its stream plays from.
    Station(String),
}

/// An empty provider id, which names no song. It is what a stored record without an id reads as.
impl Default for TrackId {
    fn default() -> Self {
        Self::Provider(String::new())
    }
}

impl TrackId {
    /// The id the signed-in provider knows the song by, or `None` for a file or a station.
    pub fn provider(&self) -> Option<&str> {
        match self {
            Self::Provider(id) => Some(id),
            Self::Local(_) | Self::Station(_) => None,
        }
    }

    /// The provider's own id, or an error for a file or a station, which no provider plays.
    pub fn require_provider(&self) -> anyhow::Result<&str> {
        self.provider()
            .ok_or_else(|| anyhow::anyhow!("a file or a station is no provider's song"))
    }

    /// The provider's own id, given up by value.
    pub fn into_provider(self) -> Option<String> {
        match self {
            Self::Provider(id) => Some(id),
            Self::Local(_) | Self::Station(_) => None,
        }
    }

    pub fn local(&self) -> Option<&Path> {
        match self {
            Self::Local(path) => Some(path),
            Self::Provider(_) | Self::Station(_) => None,
        }
    }

    /// The address a station's stream plays from.
    pub fn station(&self) -> Option<&str> {
        match self {
            Self::Station(address) => Some(address),
            Self::Provider(_) | Self::Local(_) => None,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub fn is_station(&self) -> bool {
        matches!(self, Self::Station(_))
    }

    /// Whether it means nothing to people elsewhere: a file on this disk, or a station only this
    /// listener's network reaches.
    pub fn is_private(&self) -> bool {
        match self {
            Self::Local(_) => true,
            Self::Station(address) => !stations::is_open(address),
            Self::Provider(_) => false,
        }
    }

    /// Whether it plays through the engine of local files rather than the provider's: a file on
    /// disk or a station. Neither can be handed to another device.
    pub fn plays_locally(&self) -> bool {
        !matches!(self, Self::Provider(_))
    }
}

/// The text form storage, Sessions and the provider calls read back with [`TrackId::from`]. It
/// spells a station's address out, so a log names a station some other way.
impl fmt::Display for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider(id) => f.write_str(id),
            Self::Local(path) => write!(f, "{LOCAL_TRACK_PREFIX}{}", path.display()),
            Self::Station(address) => write!(f, "{STATION_PREFIX}{address}"),
        }
    }
}

/// Compares with the text form without spelling it out, for an id that comes in as text.
impl PartialEq<str> for TrackId {
    fn eq(&self, text: &str) -> bool {
        match self {
            Self::Provider(id) => id == text,
            Self::Local(path) => text
                .strip_prefix(LOCAL_TRACK_PREFIX)
                .is_some_and(|text| path.as_os_str() == text),
            Self::Station(address) => text.strip_prefix(STATION_PREFIX) == Some(address),
        }
    }
}

impl From<&str> for TrackId {
    fn from(id: &str) -> Self {
        if let Some(address) = id.strip_prefix(STATION_PREFIX) {
            return Self::Station(address.to_owned());
        }
        if let Some(path) = id.strip_prefix(LOCAL_TRACK_PREFIX) {
            return Self::Local(PathBuf::from(path));
        }
        Self::Provider(id.to_owned())
    }
}

impl From<String> for TrackId {
    fn from(id: String) -> Self {
        match id.starts_with(STATION_PREFIX) || id.starts_with(LOCAL_TRACK_PREFIX) {
            true => Self::from(id.as_str()),
            false => Self::Provider(id),
        }
    }
}

impl From<&String> for TrackId {
    fn from(id: &String) -> Self {
        Self::from(id.as_str())
    }
}

impl serde::Serialize for TrackId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for TrackId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}
