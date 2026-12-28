//! The pages of the users of a Subsonic server, who are known by their usernames. The server
//! tells everyone who owns a playlist, and what a user plays and stars only to that user.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::answer::Bounded as _;
use music::features::Profiles;
use music::{
    Album, Contributor, GenreItem, MusicApi as _, SHELF, Track, UserDetail, UserShelf,
    UserShelfKind, escape, picture,
};
use opensubsonic::AlbumListOptions;
use opensubsonic::api::lists::AlbumListType;
use opensubsonic::data::Child;
use reqwest::Method;
use reqwest::header::CONTENT_TYPE;

use crate::client::{COVER, Starred, SubsonicClient};

/// How long a picture is waited for. Navidrome may send the request on to Gravatar.
const PICTURE_WAIT: Duration = Duration::from_secs(5);
/// Where Navidrome sends a request for the picture of a user with an email address.
const GRAVATAR: &str = "gravatar.com";

/// What the server keeps about the listening of the user who asks.
#[derive(Default)]
struct Listening {
    top_tracks: Vec<Track>,
    recent_tracks: Vec<Track>,
    top_albums: Vec<Album>,
    recent_albums: Vec<Album>,
    starred: Starred,
}

#[async_trait]
impl Profiles for SubsonicClient {
    /// The listener's own page adds what they play and star. A username the server does not know
    /// opens a page with the name alone, since an ordinary user cannot ask who exists. Only a
    /// server that does not answer at all is an error.
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let listening = async {
            match self.is_listener(user_id) {
                true => self.listening().await,
                false => Listening::default(),
            }
        };
        let (alive, who, playlists, listening) = tokio::join!(
            self.profile(),
            self.account(user_id),
            self.playlists(),
            listening,
        );
        alive?;
        let who = who?;
        let playlists = playlists
            .inspect_err(|error| {
                log::warn!("subsonic: cannot read the playlists of a user: {error:#}");
            })
            .unwrap_or_default();
        let made = playlists
            .into_iter()
            .filter(|playlist| playlist.owner.eq_ignore_ascii_case(user_id))
            .collect();

        let shelves = [
            UserShelf::of(
                UserShelfKind::TopTracks,
                listening.top_tracks,
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::RecentTracks,
                listening.recent_tracks,
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::LikedTracks,
                listening.starred.songs,
                GenreItem::Track,
            ),
            UserShelf::of(UserShelfKind::Playlists, made, GenreItem::Playlist),
            UserShelf::of(
                UserShelfKind::TopAlbums,
                listening.top_albums,
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::RecentAlbums,
                listening.recent_albums,
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::Albums,
                listening.starred.albums,
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::Artists,
                listening.starred.artists,
                GenreItem::Artist,
            ),
        ];
        Ok(UserDetail {
            handle: (who.name.to_lowercase() != user_id.to_lowercase()).then(|| user_id.to_owned()),
            who,
            shelves: shelves.into_iter().flatten().collect(),
            ..UserDetail::default()
        })
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let (name, avatar) = tokio::join!(self.shown_name(user_id), self.picture(user_id));
        Ok(Contributor {
            id: user_id.to_owned(),
            name: name.unwrap_or_else(|| user_id.to_owned()),
            avatar,
        })
    }
}

impl SubsonicClient {
    /// Whether `user_id` is the listener. The server signs a user in under any spelling of their
    /// name and answers with the stored one, so case does not count.
    fn is_listener(&self, user_id: &str) -> bool {
        user_id.eq_ignore_ascii_case(&self.username)
    }

    /// What the listener plays and stars. Subsonic ranks albums by plays but not songs, so the
    /// songs come from the albums played most and last, each album read once.
    async fn listening(&self) -> Listening {
        let most = || AlbumListOptions::new().size(SHELF as i32);
        let (top_albums, recent_albums, starred) = tokio::join!(
            self.album_list(AlbumListType::Frequent, most()),
            self.album_list(AlbumListType::Recent, most()),
            self.starred(),
        );
        let mut starred = starred
            .inspect_err(|error| log::warn!("subsonic: cannot read the starred items: {error:#}"))
            .unwrap_or_default();
        starred.songs.sort_by_key(|song| Reverse(song.added_at));
        starred.albums.sort_by_key(|album| Reverse(album.added_at));
        starred
            .artists
            .sort_by_key(|artist| Reverse(artist.added_at));

        let ids: HashSet<String> = top_albums
            .iter()
            .chain(&recent_albums)
            .map(|album| album.id.to_string())
            .collect();
        let songs = self.songs_of(ids.into_iter().collect()).await;
        let mut top_tracks: Vec<Track> = most_played(&songs)
            .into_iter()
            .map(|song| self.song(song.clone()))
            .collect();
        let mut recent_tracks = self.last_played(&songs);
        for shelf in [&mut top_tracks, &mut recent_tracks, &mut starred.songs] {
            shelf.truncate(SHELF);
        }
        tokio::join!(
            self.mark_subtitles(&mut top_tracks),
            self.mark_subtitles(&mut recent_tracks),
            self.mark_subtitles(&mut starred.songs),
        );
        Listening {
            top_tracks,
            recent_tracks,
            top_albums,
            recent_albums,
            starred,
        }
    }

    /// The name an admin gave a user, which only Navidrome keeps. It tells listeners their own,
    /// and an admin everyone's.
    async fn shown_name(&self, user_id: &str) -> Option<String> {
        self.navidrome_release().await?;
        let account = self
            .navidrome_account()
            .await
            .inspect_err(|error| log::info!("subsonic: cannot ask who a user is: {error:#}"))
            .ok()?;
        let name = match self.is_listener(user_id) {
            true => account.name,
            false if account.admin => self
                .named_user(user_id)
                .await
                .inspect_err(|error| log::warn!("subsonic: cannot list the users: {error:#}"))
                .ok()??,
            false => return None,
        };
        Some(name.trim().to_owned()).filter(|name| !name.is_empty())
    }

    /// The name of a user in the list Navidrome keeps for admins.
    async fn named_user(&self, user_id: &str) -> Result<Option<String>> {
        let users: Vec<serde_json::Value> = self
            .navidrome_send(Method::GET, "/api/user", None)
            .await?
            .error_for_status()
            .context("navidrome refused to list its users")?
            .json_within()
            .await
            .context("navidrome listed its users with no json")?;
        Ok(users
            .iter()
            .find(|user| {
                user["userName"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(user_id))
            })
            .and_then(|user| user["name"].as_str())
            .map(str::to_owned))
    }

    /// The address of a user's picture, or `None` when they have none of their own. A picture
    /// Navidrome serves itself is the logo it shows for everyone, so only one it finds on
    /// Gravatar counts, and Gravatar is asked not to stand in one of its own.
    async fn picture(&self, user_id: &str) -> Option<String> {
        let address = format!(
            "{}/rest/getAvatar?{}&username={}",
            self.server,
            self.signed,
            escape::component(user_id)
        );
        let mut found = self.image_at(&address).await?;
        if found.host_str().is_some_and(is_gravatar) {
            found.set_query(Some(&format!("s={COVER}&d=404")));
            return self.image_at(found.as_str()).await.map(String::from);
        }
        match self.navidrome_release().await {
            Some(_) => None,
            None => Some(address),
        }
    }

    /// Where the image at `address` is in the end, after every redirect. A server without a
    /// picture answers with an error or in json.
    async fn image_at(&self, address: &str) -> Option<reqwest::Url> {
        let read = async {
            let request = reqwest::Request::new(Method::GET, address.parse()?);
            // the address signs the listener in, so it must not follow the redirect as a referer
            let answer = tokio::time::timeout(PICTURE_WAIT, picture::send(request)).await??;
            anyhow::Ok(
                answer
                    .error_for_status()
                    .map_err(reqwest::Error::without_url)?,
            )
        };
        let answer = read
            .await
            .inspect_err(|error| log::info!("subsonic: a user has no picture: {error:#}"))
            .ok()?;
        let kind = answer.headers().get(CONTENT_TYPE)?.to_str().ok()?;
        kind.starts_with("image/").then(|| answer.url().clone())
    }
}

/// Whether `host` is Gravatar or one of its mirrors.
fn is_gravatar(host: &str) -> bool {
    host.strip_suffix(GRAVATAR)
        .is_some_and(|front| front.is_empty() || front.ends_with('.'))
}

/// The songs with a play to their name, the most played first and, among equals, the one played
/// last.
fn most_played(songs: &[Child]) -> Vec<&Child> {
    let mut played: Vec<&Child> = songs
        .iter()
        .filter(|song| song.play_count.is_some_and(|count| count > 0))
        .collect();
    played.sort_by_key(|song| {
        Reverse((
            song.play_count,
            music::iso_8601_to_epoch(song.played.as_deref()),
        ))
    });
    played
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_played_leave_out_the_unheard_and_settle_ties_by_the_last_play() {
        let song = |id: &str, plays: serde_json::Value, played: &str| -> Child {
            serde_json::from_value(serde_json::json!({
                "id": id, "isDir": false, "title": id, "playCount": plays, "played": played,
            }))
            .unwrap()
        };
        let songs = [
            song("old", 2.into(), "2026-01-01T00:00:00Z"),
            song("never", 0.into(), "2026-03-01T00:00:00Z"),
            song("uncounted", serde_json::Value::Null, "2026-03-01T00:00:00Z"),
            song("new", 2.into(), "2026-02-01T00:00:00Z"),
            song("most", 5.into(), "2025-01-01T00:00:00Z"),
        ];
        let ids: Vec<_> = most_played(&songs)
            .iter()
            .map(|song| song.id.as_str())
            .collect();
        assert_eq!(ids, ["most", "new", "old"]);
    }
}
