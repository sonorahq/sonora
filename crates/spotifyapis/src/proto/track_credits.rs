//! The credits of one track as the desktop client's credits dialog shows them.

use anyhow::Result;
use serde::Deserialize;

use super::{component, null_default};
use crate::{Session, http};

const ENDPOINT: &str = "/track-credits-view/v0/experimental";

/// Everyone Spotify credits on a track, grouped as its credits dialog groups them.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TrackCredits {
    #[serde(deserialize_with = "null_default")]
    pub role_credits: Vec<RoleCredits>,
    /// The labels and distributors that supplied the credits.
    #[serde(deserialize_with = "null_default")]
    pub source_names: Vec<String>,
}

/// One group of the dialog, such as `Performers`, `Writers` or `Producers`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RoleCredits {
    #[serde(deserialize_with = "null_default")]
    pub role_title: String,
    #[serde(deserialize_with = "null_default")]
    pub artists: Vec<CreditedArtist>,
}

/// A person in a group, with what they did in lowercase English, such as `composer`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CreditedArtist {
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    /// A `spotify:artist:` uri, empty for someone with no artist page.
    #[serde(deserialize_with = "null_default")]
    pub uri: String,
    #[serde(deserialize_with = "null_default")]
    pub subroles: Vec<String>,
}

impl Session {
    /// Reads everyone Spotify credits on a track.
    pub async fn track_credits(&self, track_id: &str) -> Result<TrackCredits> {
        let path = format!("{ENDPOINT}/{}/credits", component(track_id));
        http::get_json(self, &path, reqwest::header::HeaderMap::new()).await
    }
}
