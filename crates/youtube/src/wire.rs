use std::time::Duration;

use music::{
    Album, AlbumDetail, Artist, ArtistProfile, ArtistRef, Playlist, PlaylistDetail, ReleaseType,
    Track, TrackId, UserProfile,
};

/// The longer edge of a large cover, wide enough for the fullscreen player on a 2x display.
const COVER_LARGE: u32 = 1200;

pub fn track(source: ytmusic::Track, index: u32) -> Track {
    let artists = source
        .artists
        .iter()
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let artist_refs = source
        .artists
        .into_iter()
        .map(|artist| ArtistRef {
            name: artist.name,
            id: artist.id,
            channel: artist.channel,
        })
        .collect();
    Track {
        id: source.video_id.map(TrackId::Provider),
        name: source.title,
        playable: source.available,
        artists,
        artist_refs,
        album: source
            .album
            .as_ref()
            .map(|album| album.name.clone())
            .unwrap_or_default(),
        // YouTube Music names a song's own artists only
        album_artist: String::new(),
        album_id: source.album.and_then(|album| album.id),
        cover: cover(&source.thumbnails),
        duration: source.duration.unwrap_or(Duration::ZERO),
        added_at: None,
        added_by: None,
        playcount: None,
        popularity: 0,
        explicit: source.explicit,
        track_number: index + 1,
        disc_number: 1,
        isrc: None,
        tags: Vec::new(),
        languages: Vec::new(),
        credits: Vec::new(),
        ..Track::default()
    }
}

pub fn album(source: ytmusic::Album) -> Album {
    let artists = source
        .artists
        .iter()
        .map(|artist| artist.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Album {
        id: source.browse_id,
        name: source.title,
        artists,
        artist_refs: source
            .artists
            .into_iter()
            .map(|artist| ArtistRef {
                name: artist.name,
                id: artist.id,
                channel: artist.channel,
            })
            .collect(),
        cover: cover(&source.thumbnails),
        cover_large: cover_large(&source.thumbnails),
        release_type: release_type(source.kind),
        year: source.year.unwrap_or(0),
        track_count: source.track_count.unwrap_or(0),
        release_date: music::ReleaseDate::from_parts(source.year.unwrap_or_default(), 0, 0),
        label: String::new(),
        copyrights: Vec::new(),
        added_at: None,
    }
}

pub fn album_detail(source: ytmusic::AlbumDetail) -> AlbumDetail {
    let album = album(source.album);
    let release_date = music::ReleaseDate::from_parts(album.year, 0, 0);
    let tracks = source
        .tracks
        .into_iter()
        .enumerate()
        .map(|(index, item)| Track {
            release_date,
            ..track(item, index as u32)
        })
        .collect();
    AlbumDetail { album, tracks }
}

pub fn playlist(source: ytmusic::Playlist, owned: bool, public: bool) -> Playlist {
    Playlist {
        revision: None,
        id: source.id,
        name: source.title,
        owner: source.author.unwrap_or_default(),
        owner_id: String::new(),
        owned: owned || source.owned,
        collaborative: false,
        blend: false,
        public: source.public.unwrap_or(public),
        cover: cover(&source.thumbnails),
        track_count: source.track_count.unwrap_or(0),
        modified_at: None,
        read_only: false,
    }
}

pub fn playlist_detail(source: ytmusic::PlaylistDetail) -> PlaylistDetail {
    let owned = source.playlist.owned;
    let public = source.public;
    let tracks = source
        .tracks
        .into_iter()
        .enumerate()
        .map(|(index, item)| track(item, index as u32))
        .collect();
    PlaylistDetail {
        playlist: playlist(source.playlist, owned, public),
        tracks,
        continuation: source.continuation,
    }
}

pub fn playlist_page(source: ytmusic::PlaylistPage) -> (Vec<Track>, Option<String>) {
    let tracks = source
        .tracks
        .into_iter()
        .enumerate()
        .map(|(index, item)| track(item, index as u32))
        .collect();
    (tracks, source.continuation)
}

pub fn artist(source: ytmusic::Artist) -> Artist {
    let top_tracks = source
        .top_tracks
        .into_iter()
        .enumerate()
        .map(|(index, item)| track(item, index as u32))
        .collect();
    let albums = source
        .albums
        .into_iter()
        .chain(source.singles)
        .map(album)
        .collect();
    Artist {
        name: source.name,
        cover_large: cover_large(&source.thumbnails),
        // YouTube's header picture is also the artist's portrait, so the page washes the portrait
        // out behind the hero instead of showing the same picture twice.
        banner: None,
        biography: source.description,
        monthly_listeners: None,
        followers: None,
        top_tracks,
        albums,
    }
}

pub fn artist_profile(source: &ytmusic::Artist) -> ArtistProfile {
    ArtistProfile {
        name: source.name.clone(),
        cover_large: cover_large(&source.thumbnails),
        biography: source.description.clone(),
    }
}

pub fn profile(source: ytmusic::Profile) -> UserProfile {
    UserProfile {
        avatar: source
            .thumbnails
            .last()
            .map(|thumbnail| thumbnail.url.clone()),
        id: source.email.unwrap_or_else(|| source.name.clone()),
        display_name: source.name,
    }
}

fn release_type(kind: ytmusic::AlbumKind) -> ReleaseType {
    match kind {
        ytmusic::AlbumKind::Album => ReleaseType::Album,
        ytmusic::AlbumKind::Single => ReleaseType::Single,
        ytmusic::AlbumKind::Ep => ReleaseType::Ep,
        ytmusic::AlbumKind::Compilation => ReleaseType::Compilation,
    }
}

pub fn cover(thumbnails: &[ytmusic::Thumbnail]) -> Option<String> {
    thumbnails.last().map(|thumb| thumb.url.clone())
}

/// The largest thumbnail, asked of Google's image server at `COVER_LARGE` on its longer edge
/// when the api offers less. YouTube Music hands out 544 pixels at most, though the server
/// scales the same picture to any size.
pub fn cover_large(thumbnails: &[ytmusic::Thumbnail]) -> Option<String> {
    thumbnails
        .last()
        .map(|thumb| resized(&thumb.url, COVER_LARGE))
}

/// A smaller copy of a cover on Google's image server that still covers `edge` pixels, for the
/// artwork cache. The server scales a picture to any size, so only the square size options are
/// touched: a matching `w` and `h`, or an `s` for the longer side, which leaves room for a wide
/// picture unless a `c` option crops it square. `None` for any other url, or one already no
/// larger.
pub fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    let (base, options) = url.rsplit_once('=')?;
    let host = base.strip_prefix("https://")?.split('/').next()?;
    if !(host.ends_with(".googleusercontent.com") || host.ends_with(".ggpht.com"))
        || base.contains('?')
        || options.contains(['/', '?', '&'])
    {
        return None;
    }
    let size = |prefix: char| {
        options
            .split('-')
            .find_map(|option| option.strip_prefix(prefix)?.parse::<u32>().ok())
    };
    let side = match (size('w'), size('h'), size('s')) {
        (Some(width), Some(height), None) if width == height => {
            music::cover::thumbnail_side(edge, width)?
        }
        (None, None, Some(longer)) => match options.split('-').any(|option| option == "c") {
            true => music::cover::thumbnail_side(edge, longer)?,
            false => music::cover::fitted_thumbnail_side(edge, longer)?,
        },
        _ => return None,
    };
    let options = options
        .split('-')
        .map(|option| {
            let sized = ['w', 'h', 's'].into_iter().find(|prefix| {
                option
                    .strip_prefix(*prefix)
                    .is_some_and(|value| value.parse::<u32>().is_ok())
            });
            match sized {
                Some(prefix) => format!("{prefix}{side}"),
                None => option.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("-");
    Some(format!("{base}={options}"))
}

/// Rewrites the `=w<width>-h<height>` options of a googleusercontent url so its longer edge is
/// at least `edge`, keeping the aspect and every other option. Any other url, or one already
/// that large, comes back unchanged.
fn resized(url: &str, edge: u32) -> String {
    let Some((base, options)) = url.rsplit_once('=') else {
        return url.to_owned();
    };
    if !base.contains(".googleusercontent.com/") {
        return url.to_owned();
    }
    let size = |prefix: char| {
        options
            .split('-')
            .find_map(|option| option.strip_prefix(prefix)?.parse::<u32>().ok())
    };
    let (Some(width), Some(height)) = (size('w'), size('h')) else {
        return url.to_owned();
    };
    let longer = width.max(height);
    if longer == 0 || longer >= edge {
        return url.to_owned();
    }
    let scale = |side: u32| u64::from(side) * u64::from(edge) / u64::from(longer);
    let numeric = |option: &str, prefix: char| {
        option
            .strip_prefix(prefix)
            .is_some_and(|value| value.parse::<u32>().is_ok())
    };
    let options = options
        .split('-')
        .map(|option| {
            if numeric(option, 'w') {
                format!("w{}", scale(width))
            } else if numeric(option, 'h') {
                format!("h{}", scale(height))
            } else {
                option.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("-");
    format!("{base}={options}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumbnail_shrinks_a_square_cover_to_the_edge() {
        assert_eq!(
            thumbnail_at(
                "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj",
                128
            )
            .as_deref(),
            Some("https://lh3.googleusercontent.com/abc=w128-h128-l90-rj")
        );
        assert_eq!(
            thumbnail_at("https://yt3.ggpht.com/abc=w1200-h1200-p-l90-rj", 640).as_deref(),
            Some("https://yt3.ggpht.com/abc=w768-h768-p-l90-rj")
        );
        assert_eq!(
            thumbnail_at(
                "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj",
                640
            ),
            None
        );
    }

    #[test]
    fn a_thumbnail_leaves_room_for_a_picture_sized_by_its_longer_side() {
        assert_eq!(
            thumbnail_at("https://yt3.ggpht.com/abc=s900-c-k-c0x00ffffff-no-rj", 128).as_deref(),
            Some("https://yt3.ggpht.com/abc=s128-c-k-c0x00ffffff-no-rj")
        );
        assert_eq!(
            thumbnail_at("https://yt3.ggpht.com/abc=s900-k-no-rj", 128).as_deref(),
            Some("https://yt3.ggpht.com/abc=s192-k-no-rj")
        );
    }

    #[test]
    fn a_thumbnail_refuses_a_wide_or_foreign_url() {
        assert_eq!(
            thumbnail_at("https://lh3.googleusercontent.com/abc=w540-h225-l90-rj", 64),
            None
        );
        assert_eq!(
            thumbnail_at("https://i.ytimg.com/vi/abc/sddefault.jpg", 64),
            None
        );
        assert_eq!(thumbnail_at("https://example.com/abc=w544-h544", 64), None);
        assert_eq!(
            thumbnail_at("https://lh3.googleusercontent.com/abc?p=w544-h544", 64),
            None
        );
    }
}
