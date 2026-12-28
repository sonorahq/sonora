//! The page of the listener's own Plex account. A media server lists playlists, plays and ratings
//! only to whom they belong and names nobody else, so no other account has a page.

use std::time::Duration;

use anyhow::{Result, ensure};
use async_trait::async_trait;
use music::features::Profiles;
use music::{Contributor, GenreItem, MusicApi as _, SHELF, UserDetail, UserShelf, UserShelfKind};

use crate::client::{ALBUMS, ARTISTS, FAVORITE, PlexClient, TRACKS};
use crate::tv;
use crate::wire::Item;

/// How long plex.tv may take to say more about the account. The rest of the page comes from the
/// media server and does not wait longer than this.
const ACCOUNT_WAIT: Duration = Duration::from_secs(5);

#[async_trait]
impl Profiles for PlexClient {
    /// Fails when the server is out of reach, since the name and picture alone come from the kept
    /// sign-in.
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let who = self.account(user_id).await?;
        let most_played = async {
            tokio::join!(
                self.most_played(TRACKS),
                self.most_played(ALBUMS),
                self.most_played(ARTISTS),
            )
        };
        let favorites = async {
            tokio::join!(
                self.newest_favorites(TRACKS),
                self.newest_favorites(ALBUMS),
                self.newest_favorites(ARTISTS),
            )
        };
        let (alive, card, recent, playlists, most_played, favorites) = tokio::join!(
            self.profile(),
            self.card(&who.name),
            self.recently_played(),
            self.playlists(),
            most_played,
            favorites,
        );
        alive?;
        let (top, top_albums, top_artists) = most_played;
        let (songs, albums, artists) = favorites;
        let track = |item| self.track(item);
        let album = |item| self.album(item);
        let artist = |item| self.artist_card(item);
        let shelves = [
            UserShelf::of(
                UserShelfKind::TopTracks,
                read("most played songs", top, track),
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::RecentTracks,
                read("recently played songs", recent, |track| track),
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::LikedTracks,
                read("favorite songs", songs, track),
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::Playlists,
                read("playlists", playlists, |playlist| playlist),
                GenreItem::Playlist,
            ),
            UserShelf::of(
                UserShelfKind::TopAlbums,
                read("most played albums", top_albums, album),
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::Albums,
                read("favorite albums", albums, album),
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::TopArtists,
                read("most played artists", top_artists, artist),
                GenreItem::Artist,
            ),
            UserShelf::of(
                UserShelfKind::Artists,
                read("favorite artists", artists, artist),
                GenreItem::Artist,
            ),
        ];
        Ok(UserDetail {
            who,
            handle: card.handle,
            about: card.about,
            shelves: shelves.into_iter().flatten().collect(),
            ..UserDetail::default()
        })
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let user = &self.inner.stored.user;
        ensure!(user_id == user.id, "plex has a page only for the listener");
        Ok(Contributor {
            id: user.id.clone(),
            name: user.name.clone(),
            avatar: user.avatar.clone(),
        })
    }
}

/// What plex.tv adds to the account's name and picture.
#[derive(Default)]
struct Card {
    handle: Option<String>,
    about: Option<String>,
}

impl PlexClient {
    /// What plex.tv tells of the account called `name`, or nothing when it is slow or out of
    /// reach, which a server at home does not depend on.
    async fn card(&self, name: &str) -> Card {
        let (http, client_id, token) = (
            &self.inner.tv,
            &self.inner.client_id,
            &self.inner.stored.token,
        );
        let mut card = Card::default();
        let read = async {
            let account = tv::account(http, client_id, token).await?;
            card.handle = Some(account.username).filter(|username| !username.is_empty());
            if let Some(username) = &card.handle {
                card.about = tv::about(http, client_id, token, username).await?;
            }
            anyhow::Ok(())
        };
        match tokio::time::timeout(ACCOUNT_WAIT, read).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("plex: cannot read all of the account: {error:#}"),
            Err(_) => log::warn!("plex: plex.tv took too long to describe the account"),
        }
        card.handle
            .take_if(|handle| handle.to_lowercase() == name.to_lowercase());
        card
    }

    /// The items of `kind` the listener plays the most.
    async fn most_played(&self, kind: &str) -> Result<Vec<Item>> {
        let mut items = self
            .ordered(kind, "viewCount:desc", &SHELF.to_string())
            .await?;
        items.retain(|item| item.view_count.is_some_and(|count| count > 0));
        Ok(items)
    }

    /// The favorites of `kind`, the one marked last first.
    async fn newest_favorites(&self, kind: &str) -> Result<Vec<Item>> {
        let size = SHELF.to_string();
        self.items(
            &self.section("/all"),
            &[
                ("type", kind),
                ("userRating", FAVORITE),
                ("sort", "lastRatedAt:desc"),
                ("X-Plex-Container-Start", "0"),
                ("X-Plex-Container-Size", &size),
            ],
        )
        .await
    }
}

/// The cards of one shelf, or none when it could not be read.
fn read<I, T>(what: &str, found: Result<Vec<I>>, card: impl Fn(I) -> T) -> Vec<T> {
    found
        .inspect_err(|error| log::warn!("plex: cannot read the {what} of the account: {error:#}"))
        .unwrap_or_default()
        .into_iter()
        .map(card)
        .collect()
}
