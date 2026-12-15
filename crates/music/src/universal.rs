//! Universal links on sono.rs. A universal link names a song, an album or an artist on a page
//! that lists it on every service, so whoever opens it plays it on their own.

use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;

use crate::{Isrc, SongRef, link, tls};

const PAGE: &str = "https://sono.rs";
const API: &str = "https://api.sono.rs";
/// The hosts of the catalogs sono.rs reads links of. A link anywhere else, such as a
/// self-hosted server's, is never sent, so the item is found by name instead.
const CATALOGS: [&str; 7] = [
    "open.spotify.com",
    "music.apple.com",
    "deezer.com",
    "tidal.com",
    "music.youtube.com",
    "youtube.com",
    "soundcloud.com",
];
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
/// when it points into a catalog sono.rs reads, and its name otherwise. A song whose ISRC is
/// known needs no request.
pub async fn resolve(lookup: Lookup, address: Option<String>) -> Result<String> {
    if let Lookup::Song(SongRef {
        isrc: Some(isrc), ..
    }) = &lookup
    {
        return Ok(song_link(isrc));
    }
    let address = address.filter(|address| in_catalog(address));
    let (route, by_name) = lookup.by_name();
    let query = match &address {
        Some(address) => vec![("url", address.as_str())],
        None => by_name,
    };
    #[derive(Deserialize)]
    struct Found {
        page: String,
    }
    let found: Found = tls::client()
        .get(format!("{API}/{route}"))
        .timeout(TIMEOUT)
        .query(&query)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(found.page)
}

/// Whether `address` points into a catalog sono.rs reads.
fn in_catalog(address: &str) -> bool {
    link::address(address)
        .as_ref()
        .and_then(link::host)
        .is_some_and(|host| CATALOGS.contains(&host))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_catalog_links_reach_sono_rs() {
        assert!(in_catalog(
            "https://open.spotify.com/track/2B7c0dmcoRzw4PTiyyvfw2"
        ));
        assert!(in_catalog("https://www.deezer.com/album/302127"));
        assert!(in_catalog(
            "https://music.apple.com/us/album/kid-a/1097862870"
        ));
        assert!(!in_catalog("http://192.168.1.5:8096/web/#/details?id=abc"));
        assert!(!in_catalog("https://music.example.org/rest/stream?id=1"));
        assert!(!in_catalog("file:///home/me/Music/song.flac"));
    }
}
