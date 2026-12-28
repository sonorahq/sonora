//! The page of a SoundCloud account, the accounts around it and following one.
//!
//! Every account can upload, so a profile and an artist page share one numeric id. The profile
//! shows what the person did, and points at the artist page once they uploaded something.

use std::convert::identity;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use futures::StreamExt as _;
use music::features::{AccountFollows, Circles, Profiles};
use music::{
    Circle, Contributor, Follower, GenreItem, ItemId, Pages, UserDetail, UserShelf, UserShelfKind,
};
use serde_json::Value;

use crate::api::{FAN, numeric};
use crate::client::SoundCloudClient;
use crate::wire;

/// How many ids of followed accounts one page lists, as the web player asks.
const FOLLOWED_IDS: &str = "5000";

/// Reads the items of a page of a listing for the listener with the given id.
type Read = fn(&Value, &str) -> Vec<GenreItem>;

#[async_trait]
impl Profiles for SoundCloudClient {
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let id = numeric(user_id)?;
        let user = self.raw_user(id).await?;
        let mut page = wire::account(&user).context("soundcloud answered without the account")?;
        (page.followed, page.shelves) =
            futures::join!(self.follows(id), self.user_shelves(id, &user));
        Ok(page)
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let user = self.raw_user(numeric(user_id)?).await?;
        wire::person(&user).context("soundcloud answered without the account")
    }

    /// Every account has an artist page, under the same id.
    async fn artist_page(&self, user_id: &str) -> Result<Option<ItemId>> {
        Ok(Some(ItemId::provider(numeric(user_id)?)))
    }
}

#[async_trait]
impl Circles for SoundCloudClient {
    async fn circle(&self, user_id: &str, circle: Circle) -> Result<Pages<Follower>> {
        let id = numeric(user_id)?;
        let path = match circle {
            Circle::Followers => format!("users/{id}/followers"),
            Circle::Following => format!("users/{id}/followings"),
        };
        Ok(self.paged(path, Vec::new(), followers))
    }
}

#[async_trait]
impl AccountFollows for SoundCloudClient {
    async fn set_user_followed(&self, user_id: &str, followed: bool) -> Result<()> {
        self.follow(user_id, followed).await
    }
}

impl SoundCloudClient {
    async fn raw_user(&self, id: &str) -> Result<Value> {
        self.get(&format!("users/{id}"), &[])
            .await
            .context("cannot load the account")
    }

    /// Whether the listener follows the user `id`, looked up among the ids of everyone they
    /// follow, since no answer about a user tells. `None` for the listener.
    async fn follows(&self, id: &str) -> Option<bool> {
        if id == self.user() {
            return None;
        }
        let path = format!("users/{}/followings/ids", self.user());
        let followed = self
            .all(&path, &[("limit", FOLLOWED_IDS)], |page| {
                wire::rows(page).iter().filter_map(wire::id).collect()
            })
            .await;
        match followed {
            Ok(followed) => Some(followed.iter().any(|followed| followed == id)),
            Err(error) => {
                log::warn!("soundcloud: cannot tell whether an account is followed: {error:#}");
                None
            }
        }
    }

    /// The shelves of the user `id`. What the counts of `user` say is empty is not asked for,
    /// except on the listener's own page, since the counts may leave private items out.
    async fn user_shelves(&self, id: &str, user: &Value) -> Vec<UserShelf> {
        let own = id == self.user();
        let some = |count: &str| own || user[count].as_u64() != Some(0);
        let mut asked: Vec<(UserShelfKind, String, Read)> = Vec::new();
        if some("track_count") {
            asked.push((UserShelfKind::Uploads, format!("users/{id}/tracks"), listed));
        }
        if some("playlist_count") {
            asked.push((UserShelfKind::Albums, format!("users/{id}/albums"), listed));
            let made = format!("users/{id}/playlists_without_albums");
            asked.push((UserShelfKind::Playlists, made, listed));
        }
        // the count of likes can say zero for someone with a few
        let likes = format!("users/{id}/track_likes");
        asked.push((UserShelfKind::LikedTracks, likes, wrapped));
        let reposts = format!("stream/users/{id}/reposts");
        asked.push((UserShelfKind::Reposts, reposts, wrapped));
        if some("playlist_likes_count") {
            let saved = format!("users/{id}/playlist_likes");
            asked.push((UserShelfKind::SavedPlaylists, saved, saved_playlists));
        }
        futures::stream::iter(asked)
            .map(|(kind, path, read)| self.user_shelf(kind, path, read))
            .buffered(FAN)
            .filter_map(std::future::ready)
            .collect()
            .await
    }

    async fn user_shelf(&self, kind: UserShelfKind, path: String, read: Read) -> Option<UserShelf> {
        match self
            .first(&path, kind.most(), |page| read(page, self.user()))
            .await
        {
            Ok(items) => UserShelf::of(kind, items, identity),
            Err(error) => {
                log::warn!("soundcloud: cannot read the {kind:?} of an account: {error:#}");
                None
            }
        }
    }
}

fn listed(page: &Value, me: &str) -> Vec<GenreItem> {
    wire::rows(page)
        .iter()
        .filter_map(|row| wire::genre_item(row, me))
        .collect()
}

fn wrapped(page: &Value, me: &str) -> Vec<GenreItem> {
    wire::rows(page)
        .iter()
        .filter_map(|row| wire::wrapped(row, me))
        .collect()
}

/// The playlists among a page of liked sets, which holds liked releases too.
fn saved_playlists(page: &Value, me: &str) -> Vec<GenreItem> {
    let mut items = wrapped(page, me);
    items.retain(|item| matches!(item, GenreItem::Playlist(_)));
    items
}

/// The accounts of a page. All of them open as a profile, an artist's included, which leads on to
/// the artist page.
fn followers(page: &Value) -> Vec<Follower> {
    wire::rows(page)
        .iter()
        .filter_map(wire::person)
        .map(|who| Follower { who, artist: None })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_an_account_with_uploads_leads_to_an_artist_page() {
        let account = |tracks: u64, permalink: &str| {
            let user = json!({
                "id": 1, "username": "Someone", "permalink": permalink, "track_count": tracks,
            });
            wire::account(&user).unwrap()
        };
        assert_eq!(account(0, "someone").artist, None);
        assert_eq!(account(0, "someone").handle, None);
        let uploader = account(2, "someone-else");
        assert_eq!(uploader.artist, Some(music::ItemId::provider("1")));
        assert_eq!(uploader.handle.as_deref(), Some("someone-else"));
    }

    #[test]
    fn reposts_hold_songs_and_sets_and_saved_playlists_no_releases() {
        let set = |id: u64, album: bool| json!({ "id": id, "kind": "playlist", "is_album": album });
        let page = json!({ "collection": [
            { "type": "track-repost", "track": { "id": 1, "kind": "track", "title": "Song" } },
            { "type": "playlist-repost", "playlist": set(2, false) },
            { "type": "playlist-repost", "playlist": set(3, true) },
        ] });
        assert!(matches!(
            wrapped(&page, "9").as_slice(),
            [
                GenreItem::Track(_),
                GenreItem::Playlist(_),
                GenreItem::Album(_)
            ]
        ));
        assert_eq!(saved_playlists(&page, "9").len(), 1);
    }
}
