//! Universal links on sono.rs. A universal link names a song, an album or an artist on a page
//! that lists it on every service, so whoever opens it plays it on their own.

use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;

use crate::{Isrc, SongRef, tls};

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

/// Asks sono.rs for the universal link of `lookup`. `address`, the item's link on a public
/// service, finds it exactly, and its name is asked otherwise. A song whose ISRC is known needs
/// no request without an address. With one the server is still asked, since a service can file a
/// hidden copy of a song under an ISRC no other service knows, and the song's own ISRC stands in
/// when the server cannot be reached.
pub async fn resolve(lookup: Lookup, address: Option<String>) -> Result<String> {
    let isrc = match &lookup {
        Lookup::Song(song) => song.isrc.clone(),
        _ => None,
    };
    let Some(address) = address else {
        return match isrc {
            Some(isrc) => Ok(song_link(&isrc)),
            None => ask(lookup.by_name()).await,
        };
    };
    let (route, _) = lookup.by_name();
    let found = ask((route, vec![("url", address.as_str())])).await;
    match (found, isrc) {
        (Err(error), Some(isrc)) => {
            log::warn!("links: sono.rs cannot find {address}: {error:#}");
            Ok(song_link(&isrc))
        }
        (found, _) => found,
    }
}

/// Has sono.rs look up what `link`, a universal link, shows on every service, so the page is ready
/// for whoever opens it. An app calls it as the link is copied or shared, beside handing it over. A
/// failure is only logged, since the page then looks everything up itself.
pub async fn warm(link: String) {
    let Some(address) = answer_of(&link) else {
        return;
    };
    let asked = tls::client().get(address).timeout(TIMEOUT).send().await;
    if let Err(error) = asked.and_then(|answer| answer.error_for_status()) {
        log::debug!("links: sono.rs cannot prepare {link}: {error:#}");
    }
}

/// Where the answer the page `link` draws comes from, or nothing for an address elsewhere.
fn answer_of(link: &str) -> Option<String> {
    let path = link.strip_prefix(PAGE)?;
    path.starts_with('/').then(|| format!("{API}{path}"))
}

/// The page sono.rs names for what `query` finds on `route`.
async fn ask((route, query): (&'static str, Vec<(&'static str, &str)>)) -> Result<String> {
    #[derive(Deserialize)]
    struct Found {
        page: String,
    }
    let found: Found = tls::client()
        .get(format!("{API}/{route}"))
        .timeout(TIMEOUT)
        .query(&query)
        // the whole answer waits for the slowest service, the page is known long before
        .query(&[("only", "page")])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(found.page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_universal_link_has_an_answer_to_prepare() {
        assert_eq!(
            answer_of("https://sono.rs/t?url=https%3A%2F%2Ftidal.com%2Ftrack%2F1").as_deref(),
            Some("https://api.sono.rs/t?url=https%3A%2F%2Ftidal.com%2Ftrack%2F1")
        );
        assert_eq!(answer_of("https://sono.rs.example/t/USF281621003"), None);
        assert_eq!(answer_of("https://tidal.com/track/1"), None);
    }
}
