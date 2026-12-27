//! An account's shelves in the shape the app draws the shelves of Home and genres from.

use music::{GenreSection, UserDetail, UserShelfKind};

/// The shelves of `user` in its provider's order, each titled by the Fluent key of its kind.
pub(super) fn sections(user: &UserDetail) -> Vec<GenreSection> {
    user.shelves
        .iter()
        .map(|shelf| GenreSection {
            title: title(shelf.kind).to_owned(),
            items: shelf.items.clone(),
            ..GenreSection::default()
        })
        .collect()
}

/// The Fluent key of what a shelf of `kind` is called.
fn title(kind: UserShelfKind) -> &'static str {
    match kind {
        UserShelfKind::Uploads => "user-uploads",
        UserShelfKind::TopTracks => "user-top-tracks",
        UserShelfKind::RecentTracks => "user-recent-tracks",
        UserShelfKind::LikedTracks => "user-liked-tracks",
        UserShelfKind::Reposts => "user-reposts",
        UserShelfKind::Playlists => "nav-playlists",
        UserShelfKind::SavedPlaylists => "user-saved-playlists",
        UserShelfKind::TopPlaylists => "user-top-playlists",
        UserShelfKind::Albums => "nav-albums",
        UserShelfKind::TopAlbums => "user-top-albums",
        UserShelfKind::RecentAlbums => "user-recent-albums",
        UserShelfKind::TopArtists => "user-top-artists",
        UserShelfKind::RecentArtists => "user-recent-artists",
        UserShelfKind::Artists => "nav-artists",
    }
}
