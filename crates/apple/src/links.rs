//! Apple Music's links: music.apple.com pages, with or without the name part before the id.

use music::link::{self, Linked};

const HOSTS: [&str; 3] = ["music.apple.com", "geo.music.apple.com", "itunes.apple.com"];

/// What an Apple Music link points at. A song shared from its album page is the album's address
/// with the song in `?i=`, and it opens the song.
pub(super) fn read(text: &str) -> Option<Linked> {
    let url = link::address(text)
        .filter(|url| matches!(url.scheme(), "https" | "http" | "music" | "itms" | "itmss"))?;
    if link::host(&url)? == "podcasts.apple.com" {
        let segments = link::segments(&url);
        let at = segments.iter().position(|part| *part == "podcast")?;
        return crate::podcasts::linked(segments.get(at + 1..)?.last()?, link::query(&url, "i"));
    }
    if !HOSTS.contains(&link::host(&url)?) {
        return None;
    }
    let segments = link::segments(&url);
    let at = segments
        .iter()
        .position(|part| matches!(*part, "album" | "song" | "artist" | "playlist"))?;
    let id = segments.get(at + 1..)?.last()?.to_string();
    match segments[at] {
        "album" => match link::query(&url, "i") {
            Some(song) => Some(Linked::Track(song)),
            None => Some(Linked::Album(id)),
        },
        "song" => Some(Linked::Track(id)),
        "artist" => Some(Linked::Artist(id)),
        _ => Some(Linked::Playlist(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podcast_shares_open_the_show_or_the_named_episode() {
        let url = crate::podcasts::share_url("es", "podcast:123").unwrap();
        assert!(matches!(read(&url), Some(Linked::Album(id)) if id == "podcast:123"));
        assert!(
            matches!(read(&format!("{url}?i=456")), Some(Linked::Track(id)) if id == "episode:456")
        );
        assert!(read("https://podcasts.apple.com/es/podcast/id").is_none());
    }
}
