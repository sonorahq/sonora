//! Universal links on sono.rs. A universal link names a song, an album or an artist on a page
//! that lists it on every service, so whoever opens it plays it on their own.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;

use crate::{Isrc, SongRef};

const PAGE: &str = "https://sono.rs";
const API: &str = "https://api.sono.rs";
/// How long a lookup may take before it is given up on. sono.rs asks every service in turn, so a
/// rare album can take several seconds.
const TIMEOUT: Duration = Duration::from_secs(20);

/// What sono.rs is asked to find.
#[derive(Clone, Debug)]
pub enum Lookup {
    Song(SongRef),
    Album { title: String, artist: String },
    Artist { name: String },
}

impl Lookup {
    /// The route that answers for this kind, and the query that finds it by name.
    fn by_name(&self) -> (&'static str, Vec<(&'static str, &str)>) {
        match self {
            Self::Song(song) => ("t", vec![("title", &song.title), ("artist", song.artist())]),
            Self::Album { title, artist } if artist.is_empty() => ("album", vec![("title", title)]),
            Self::Album { title, artist } => ("album", vec![("title", title), ("artist", artist)]),
            Self::Artist { name } => ("artist", vec![("name", name)]),
        }
    }
}

/// The universal link of the recording `isrc`, which needs no lookup.
pub fn song_link(isrc: &Isrc) -> String {
    format!("{PAGE}/t/{}", isrc.as_str())
}

/// Asks sono.rs for the universal link of `lookup`. The provider link `address` finds it exactly
/// when there is one, and its name otherwise. A song whose ISRC is known needs no request.
pub async fn resolve(lookup: Lookup, address: Option<String>) -> Result<String> {
    if let Lookup::Song(SongRef {
        isrc: Some(isrc), ..
    }) = &lookup
    {
        return Ok(song_link(isrc));
    }
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .unwrap_or_default()
    });
    let (route, by_name) = lookup.by_name();
    let query = match &address {
        Some(address) => vec![("url", address.as_str())],
        None => by_name,
    };
    #[derive(Deserialize)]
    struct Found {
        page: String,
    }
    let found: Found = client
        .get(format!("{API}/{route}"))
        .query(&query)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(found.page)
}
