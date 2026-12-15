//! Universal song links on sono.rs. A universal link names a recording by its ISRC, and its page
//! lists the song on every service, so whoever opens it plays it on their own.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::{Isrc, SongRef};

const PAGE: &str = "https://sono.rs";
const API: &str = "https://api.sono.rs";
/// How long the lookup of a song without a known ISRC may take before it is given up on.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The universal link of the recording `isrc`.
pub fn link(isrc: &Isrc) -> String {
    format!("{PAGE}/t/{}", isrc.as_str())
}

/// Asks sono.rs which recording `song` is and returns its universal link. The provider link
/// `address` finds the song exactly when there is one, and the title and main artist otherwise.
pub async fn resolve(song: SongRef, address: Option<String>) -> Result<String> {
    if let Some(isrc) = &song.isrc {
        return Ok(link(isrc));
    }
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .unwrap_or_default()
    });
    let query: Vec<(&str, &str)> = match &address {
        Some(address) => vec![("url", address)],
        None => vec![("title", &song.title), ("artist", song.artist())],
    };
    #[derive(Deserialize)]
    struct Found {
        isrc: String,
    }
    let found: Found = client
        .get(format!("{API}/t"))
        .query(&query)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let isrc = Isrc::read(&found.isrc).context("sono.rs answered with no ISRC")?;
    Ok(link(&isrc))
}
