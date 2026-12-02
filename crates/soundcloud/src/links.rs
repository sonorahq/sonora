//! SoundCloud's links: soundcloud.com pages, the embedded player's and api-v1's urls, the
//! `soundcloud://` addresses its apps open, and the `on.soundcloud.com` short links its share
//! sheet hands out.
//!
//! A soundcloud.com page names its user, track or set by permalink, which only SoundCloud can
//! turn into an id, so such a link reads as [`Linked::Short`]. The app then fetches the page and
//! asks again with the addresses on it, and the first one that reads is the embedded player's,
//! whose `url` is the api url of the page's item, with its numeric id.

use music::link::{self, Linked};

use crate::wire::{self, SYSTEM};

const HOST: &str = "soundcloud.com";
const SHORT_HOST: &str = "on.soundcloud.com";
const PLAYER_HOST: &str = "w.soundcloud.com";
const API_HOSTS: [&str; 2] = ["api.soundcloud.com", "api-v2.soundcloud.com"];
const APP_SCHEME: &str = "soundcloud://";

/// The first parts of a soundcloud.com path that are pages of the site rather than a user.
const SITE: &[&str] = &[
    "artists",
    "charts",
    "connect",
    "creators",
    "discover",
    "feed",
    "for-artists",
    "imprint",
    "jobs",
    "logout",
    "messages",
    "mobile",
    "notifications",
    "pages",
    "people",
    "popular",
    "pro",
    "search",
    "settings",
    "signin",
    "signup",
    "stations",
    "stream",
    "tags",
    "terms-of-use",
    "upload",
    "you",
];

/// What a SoundCloud link points at.
pub(super) fn read(text: &str) -> Option<Linked> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix(APP_SCHEME) {
        return app(rest);
    }
    let url = link::address(text)?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let segments = link::segments(&url);
    match link::host(&url)? {
        SHORT_HOST => Some(Linked::Short),
        PLAYER_HOST => api(&link::address(&link::query(&url, "url")?)?),
        HOST => page(&segments),
        host if API_HOSTS.contains(&host) => api(&url),
        _ => None,
    }
}

/// An api url, `api.soundcloud.com/tracks/1`, whose id may also be an escaped urn, as in
/// `tracks/soundcloud%3Atracks%3A1`.
fn api(url: &reqwest::Url) -> Option<Linked> {
    if !link::host(url).is_some_and(|host| API_HOSTS.contains(&host)) {
        return None;
    }
    let segments = link::segments(url);
    let [kind, id, ..] = segments.as_slice() else {
        return None;
    };
    linked(kind, numeric(id)?)
}

/// An address of the apps, as in `soundcloud://sounds:1`.
fn app(rest: &str) -> Option<Linked> {
    let (kind, id) = rest.trim_end_matches('/').split_once(':')?;
    linked(kind, numeric(id)?)
}

/// A soundcloud.com page. A SoundCloud mix or station is named by its urn without the prefix,
/// as in `discover/sets/artist-stations:1`, except for a mix made for one listener, which names
/// them by username and cannot be read back into an id.
fn page(segments: &[&str]) -> Option<Linked> {
    match segments {
        [] => None,
        ["discover", "sets", permalink, ..] => {
            let permalink = unescaped(permalink);
            (!permalink.contains("::")).then(|| Linked::Playlist(format!("{SYSTEM}{permalink}")))
        }
        [first, ..] if SITE.contains(first) => None,
        _ => Some(Linked::Short),
    }
}

/// What a kind of item and its id link to. A user is opened as an artist.
fn linked(kind: &str, id: String) -> Option<Linked> {
    match kind {
        "tracks" | "sounds" => Some(Linked::Track(id)),
        "playlists" => Some(Linked::Playlist(id)),
        "users" => Some(Linked::Artist(id)),
        _ => None,
    }
}

/// The numeric id at the end of a path part, alone or as the last part of a urn.
fn numeric(part: &str) -> Option<String> {
    let part = unescaped(part);
    let id = part.rsplit(':').next()?;
    wire::is_number(id).then(|| id.to_owned())
}

/// A path part with its escaped colons read back.
fn unescaped(part: &str) -> String {
    part.replace("%3A", ":").replace("%3a", ":")
}
