//! The rules of an account's page: what a follow changes on it, which artist it stands for, how the
//! people around it are read and what its shelves are called.

use anyhow::Result;
use music::{Follower, Pages, SavedArtist, UserDetail, UserShelfKind};

/// Marks `user` as followed or not, one follower more or fewer. Nothing is counted twice when it
/// is marked so already, and an account that cannot be followed, as the listener's own, stays so.
pub fn follow(user: &mut UserDetail, followed: bool) {
    if user.followed != Some(!followed) {
        return;
    }
    user.followed = Some(followed);
    user.followers = user.followers.map(|count| match followed {
        true => count.saturating_add(1),
        false => count.saturating_sub(1),
    });
}

/// The followed artist `user` becomes, for an account that also puts out music.
pub fn as_artist(user: &UserDetail) -> Option<SavedArtist> {
    Some(SavedArtist {
        id: user.artist.clone()?,
        name: user.who.name.clone(),
        cover: user.who.avatar.clone(),
        added_at: None,
    })
}

/// The next page that holds anyone, with the rest of the listing while more may follow. An empty
/// page is passed over, since it draws no row that could ask for the one after it.
pub async fn next(mut pages: Pages<Follower>) -> Result<(Vec<Follower>, Option<Pages<Follower>>)> {
    while let Some(page) = pages.recv().await {
        let page = page?;
        if !page.items.is_empty() {
            return Ok((page.items, Some(pages)));
        }
    }
    Ok((Vec::new(), None))
}

/// The Fluent key of what a shelf of `kind` is called.
pub fn title(kind: UserShelfKind) -> &'static str {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_counts_once_and_a_refusal_takes_it_back() {
        let mut user = UserDetail {
            followers: Some(7),
            followed: Some(false),
            ..UserDetail::default()
        };

        follow(&mut user, true);
        follow(&mut user, true);
        assert_eq!((user.followed, user.followers), (Some(true), Some(8)));

        follow(&mut user, false);
        assert_eq!((user.followed, user.followers), (Some(false), Some(7)));

        user.followed = None;
        follow(&mut user, true);
        assert_eq!((user.followed, user.followers), (None, Some(7)));
    }
}
