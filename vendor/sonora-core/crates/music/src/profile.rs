//! The page of an account on a provider: who it is, what it shows to everyone and the accounts
//! around it. [`crate::features::Profiles`] reads one.

use crate::{Contributor, GenreItem, ItemId};

/// The most items a provider puts on one shelf of a profile, so a page never reads or draws a
/// whole library. [`UserShelfKind::most`] knows the one exception.
pub const SHELF: usize = 30;

/// An account's page, holding only what the account shows to the listener.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserDetail {
    /// Its id is the one the page was asked for, in the form `UserProfile::page`,
    /// `Playlist::owner_id` and a comment's author carry it.
    pub who: Contributor,
    /// The unique name others find the account by, without a leading `@`. `None` when the
    /// service has none or it says the same as the shown name.
    pub handle: Option<String>,
    /// What the account wrote about itself, as plain text.
    pub about: Option<String>,
    /// The link that opens the page on the service, or `None` where it has no public one.
    pub url: Option<String>,
    /// A wide picture for the top of the page.
    pub banner: Option<String>,
    /// Left empty rather than zero when the service does not say.
    pub followers: Option<u64>,
    pub following: Option<u64>,
    /// Whether the listener follows the account. `None` for their own and wherever the service
    /// does not tell.
    pub followed: Option<bool>,
    /// The artist page of the same account, for one that also puts out music. Following either
    /// one follows both.
    pub artist: Option<ItemId>,
    /// In the order the page shows them. A provider leaves an empty shelf out.
    pub shelves: Vec<UserShelf>,
}

/// One row of an account's page.
#[derive(Clone, Debug, PartialEq)]
pub struct UserShelf {
    pub kind: UserShelfKind,
    pub items: Vec<GenreItem>,
}

impl UserShelf {
    /// The shelf of `items`, cut to what a shelf of `kind` may hold, or `None` without any.
    pub fn of<T>(kind: UserShelfKind, items: Vec<T>, item: fn(T) -> GenreItem) -> Option<Self> {
        let items: Vec<_> = items.into_iter().take(kind.most()).map(item).collect();
        (!items.is_empty()).then_some(Self { kind, items })
    }
}

/// What a shelf of a profile holds. The app names the shelf from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UserShelfKind {
    /// Songs the account uploaded itself.
    Uploads,
    TopTracks,
    RecentTracks,
    LikedTracks,
    /// Songs and playlists the account passed on to its followers.
    Reposts,
    /// Playlists the account made.
    Playlists,
    /// Playlists of others the account saved.
    SavedPlaylists,
    /// Playlists the account plays the most, whoever made them.
    TopPlaylists,
    Albums,
    TopAlbums,
    RecentAlbums,
    TopArtists,
    RecentArtists,
    /// Artists the account follows or marked as favorites.
    Artists,
}

impl UserShelfKind {
    /// The most playlists of its own a profile lists.
    pub const PLAYLISTS: usize = 200;

    /// The most items a shelf of this kind holds.
    pub fn most(self) -> usize {
        match self {
            Self::Playlists => Self::PLAYLISTS,
            _ => SHELF,
        }
    }
}

/// One side of who follows whom around an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Circle {
    Followers,
    Following,
}

/// An account in someone's [`Circle`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Follower {
    pub who: Contributor,
    /// The artist page that stands for the account, on a service whose accounts follow artists
    /// and people in one list. `None` opens the account's profile.
    pub artist: Option<ItemId>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SavedArtist;

    #[test]
    fn a_shelf_is_cut_to_its_kind_and_an_empty_one_is_no_shelf() {
        let shelf = |kind, count| {
            let artists = vec![SavedArtist::default(); count];
            UserShelf::of(kind, artists, GenreItem::Artist).map(|shelf| shelf.items.len())
        };

        assert_eq!(shelf(UserShelfKind::Artists, 0), None);
        assert_eq!(shelf(UserShelfKind::Artists, SHELF + 1), Some(SHELF));
        assert_eq!(shelf(UserShelfKind::Playlists, SHELF + 1), Some(SHELF + 1));
    }
}
