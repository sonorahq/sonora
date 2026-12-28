//! The pages of the users of a Jellyfin server. It tells everyone a user's name and picture, and
//! what someone plays, marks and collects only to themselves.

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::Profiles;
use music::{
    Contributor, GenreItem, MusicApi as _, SHELF, UserDetail, UserShelf, UserShelfKind, escape,
};

use crate::client::{JellyfinClient, Query};
use crate::wire::{self, Item, Items};

/// The order favorites come in. Jellyfin does not say when one was marked, so the newest in the
/// library lead.
const NEWEST: &str = "DateCreated,SortName";

#[async_trait]
impl Profiles for JellyfinClient {
    /// Anyone but the listener is a name and a picture. The server lists a playlist of theirs
    /// without saying whose it is, so none can stand on their page.
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        if user_id != self.user_id() {
            return Ok(UserDetail {
                who: self.account(user_id).await?,
                ..UserDetail::default()
            });
        }

        let (who, top, recent, songs, playlists, albums, artists) = tokio::join!(
            self.account(user_id),
            self.heard("PlayCount,DatePlayed", SHELF),
            self.heard("DatePlayed", SHELF),
            self.favorites("/Items", Query::kind("Audio").favorites()),
            self.playlists(),
            self.favorites("/Items", Query::kind("MusicAlbum").favorites()),
            self.favorites("/Artists", Query::default().with("isFavorite", "true")),
        );
        let top = read("most played songs", top);
        let top_albums = self.albums_of(&top).await;
        let mut playlists = read("playlists", playlists);
        playlists.retain(|playlist| playlist.owned);
        let shelves = [
            UserShelf::of(UserShelfKind::TopTracks, top, GenreItem::Track),
            UserShelf::of(
                UserShelfKind::RecentTracks,
                read("recently played songs", recent),
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::LikedTracks,
                self.cards("favorite songs", songs, wire::Covers::track),
                GenreItem::Track,
            ),
            UserShelf::of(UserShelfKind::Playlists, playlists, GenreItem::Playlist),
            UserShelf::of(UserShelfKind::TopAlbums, top_albums, GenreItem::Album),
            UserShelf::of(
                UserShelfKind::Albums,
                self.cards("favorite albums", albums, wire::Covers::album),
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::Artists,
                self.cards("favorite artists", artists, wire::Covers::artist),
                GenreItem::Artist,
            ),
        ];
        Ok(UserDetail {
            who: who?,
            shelves: shelves.into_iter().flatten().collect(),
            ..UserDetail::default()
        })
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let path = format!("/Users/{}", escape::component(user_id));
        let user: wire::User = self
            .get(&path, &Query::default())
            .await
            .context("cannot read a jellyfin user")?;
        Ok(Contributor {
            id: user_id.to_owned(),
            name: user.name.context("the jellyfin user has no name")?,
            avatar: self
                .covers
                .avatar(user_id, user.primary_image_tag.as_deref()),
        })
    }
}

impl JellyfinClient {
    /// A shelf's worth of what `query` finds on `path` among the listener's favorites.
    async fn favorites(&self, path: &str, query: Query) -> Result<Vec<Item>> {
        let query = query
            .with("userId", self.user_id())
            .newest(NEWEST)
            .limit(SHELF);
        Ok(self.get::<Items>(path, &query).await?.items)
    }

    fn cards<T>(
        &self,
        what: &str,
        found: Result<Vec<Item>>,
        card: fn(&wire::Covers, Item) -> T,
    ) -> Vec<T> {
        read(what, found)
            .into_iter()
            .map(|item| card(&self.covers, item))
            .collect()
    }
}

/// What a shelf holds, or nothing when it could not be read.
fn read<T>(what: &str, found: Result<Vec<T>>) -> Vec<T> {
    found
        .inspect_err(|error| log::warn!("jellyfin: cannot read the {what} of a user: {error:#}"))
        .unwrap_or_default()
}
