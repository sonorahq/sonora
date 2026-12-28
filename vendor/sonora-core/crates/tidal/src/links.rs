//! TIDAL's links: tidal.com and listen.tidal.com pages, and the `tidal://` addresses its website
//! opens the app with.

use music::link::{self, Linked};

use crate::wire::MIX;

const HOSTS: [&str; 2] = ["tidal.com", "listen.tidal.com"];

/// What a TIDAL link points at. A mix opens as the playlist the client reads mixes as, and a
/// handle, as in tidal.com/@name, as an account whose id keeps the `@`.
pub(super) fn read(text: &str) -> Option<Linked> {
    let url = link::address(text)?;
    let mut segments = link::segments(&url);
    match url.scheme() {
        // the app's own addresses put the kind where a host would be, as in tidal://track/1
        "tidal" => segments.insert(0, url.host_str()?),
        "https" | "http" if HOSTS.contains(&link::host(&url)?) => {}
        _ => return None,
    }
    if let Some(handle) = segments.first().filter(|part| part.starts_with('@')) {
        return Some(Linked::User((*handle).to_owned()));
    }
    let at = segments.iter().position(|part| {
        matches!(
            *part,
            "track" | "album" | "artist" | "playlist" | "mix" | "user"
        )
    })?;
    let id = (*segments.get(at + 1)?).to_owned();
    match segments[at] {
        "track" => Some(Linked::Track(id)),
        "album" => Some(Linked::Album(id)),
        "artist" => Some(Linked::Artist(id)),
        "user" => Some(Linked::User(id)),
        "mix" => Some(Linked::Playlist(format!("{MIX}{id}"))),
        _ => Some(Linked::Playlist(id)),
    }
}

#[cfg(test)]
mod tests {
    use music::link::Linked;

    use super::read;

    #[test]
    fn an_account_opens_by_its_id_and_by_its_handle() {
        for link in [
            "https://tidal.com/user/42",
            "https://tidal.com/browse/user/42",
        ] {
            assert!(matches!(read(link), Some(Linked::User(id)) if id == "42"));
        }
        assert!(
            matches!(read("https://tidal.com/@someone"), Some(Linked::User(id)) if id == "@someone")
        );
    }
}
