//! The pages of Deezer accounts. The gateway answers who an account is and the first rows of
//! everything it shows, and the public api the longer lists behind them.

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use music::features::{AccountFollows, Circles, Profiles};
use music::{
    Circle, Contributor, Follower, GenreItem, Page, Pages, Playlist, SHELF, UserDetail, UserShelf,
    UserShelfKind, escape,
};
use serde_json::{Value, json};

use crate::client::DeezerClient;
use crate::wire;

/// How many accounts one page of a circle asks for.
const CIRCLE_PAGE: usize = 100;
/// The tab that opens with an account's page and holds the first rows of every other one.
const HOME: &str = "home";
/// The tab of an account's favorite songs, the only one whose length can be asked for, which makes
/// it the shortest way to who an account is.
const LOVED: &str = "loved";

#[async_trait]
impl Profiles for DeezerClient {
    /// An account that keeps its page private comes back with its name alone.
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let page = self
            .profile_page(user_id, HOME, SHELF as u32)
            .await
            .context("cannot read a deezer profile")?;
        let data = &page["DATA"];
        let who = wire::account(&data["USER"]).context("the deezer profile names no account")?;
        let listener = self.user_id().await;
        let own = who.id == listener;
        if wire::hidden(data) && !own {
            return Ok(UserDetail {
                url: Some(page_url(&who.id)),
                who,
                ..UserDetail::default()
            });
        }

        let home = &page["TAB"][HOME];
        let (top, loved, playlists, albums, artists) = tokio::join!(
            self.shelf(&home["top_track"], user_id, "charts/tracks"),
            self.loved(&data["USER"]),
            self.playlist_rows(&home["playlists"], user_id),
            self.shelf(&home["albums"], user_id, "albums"),
            self.shelf(&home["artists"], user_id, "artists"),
        );
        let (made, saved) = playlists
            .iter()
            .filter_map(|row| wire::playlist(row, &listener))
            .map(|playlist| credit(playlist, &who))
            .partition(|playlist: &Playlist| playlist.owner_id == who.id);
        let shelves = [
            UserShelf::of(
                UserShelfKind::TopTracks,
                read(&top, wire::track),
                GenreItem::Track,
            ),
            UserShelf::of(
                UserShelfKind::LikedTracks,
                read(&loved, wire::track),
                GenreItem::Track,
            ),
            UserShelf::of(UserShelfKind::Playlists, made, GenreItem::Playlist),
            UserShelf::of(UserShelfKind::SavedPlaylists, saved, GenreItem::Playlist),
            UserShelf::of(
                UserShelfKind::TopAlbums,
                read(wire::rows(&home["top_album"]), wire::album),
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::Albums,
                read(&albums, wire::album),
                GenreItem::Album,
            ),
            UserShelf::of(
                UserShelfKind::TopArtists,
                read(wire::rows(&home["top_artist"]), wire::saved_artist),
                GenreItem::Artist,
            ),
            UserShelf::of(
                UserShelfKind::Artists,
                read(&artists, wire::saved_artist),
                GenreItem::Artist,
            ),
        ];
        Ok(UserDetail {
            followers: wire::number(data, &["NB_FOLLOWER"]),
            following: wire::number(data, &["NB_FOLLOWING"]),
            followed: data["FOLLOW"].as_bool().filter(|_| !own),
            shelves: shelves.into_iter().flatten().collect(),
            url: Some(page_url(&who.id)),
            who,
            ..UserDetail::default()
        })
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let page = self
            .profile_page(user_id, LOVED, 1)
            .await
            .context("cannot read a deezer profile")?;
        wire::account(&page["DATA"]["USER"]).context("the deezer profile names no account")
    }
}

#[async_trait]
impl Circles for DeezerClient {
    /// The public api pages through the circle of an account with a public page. The listener's own
    /// comes from the gateway in one piece, which answers for a private page as well.
    async fn circle(&self, user_id: &str, circle: Circle) -> Result<Pages<Follower>> {
        let (sink, pages) = tokio::sync::mpsc::channel(1);
        if user_id == self.user_id().await {
            let tab = match circle {
                Circle::Followers => "followers",
                Circle::Following => "following",
            };
            let page = self
                .profile_tab(tab)
                .await
                .context("cannot list the accounts around the listener")?;
            sink.send(Ok(circle_page(&page, page.len()))).await.ok();
            return Ok(pages);
        }

        let side = match circle {
            Circle::Followers => "followers",
            Circle::Following => "followings",
        };
        let path = format!("/user/{}/{side}", escape::component(user_id));
        let client = self.clone();
        tokio::spawn(async move {
            for index in (0..).step_by(CIRCLE_PAGE) {
                let page = client
                    .public(&format!("{path}?index={index}&limit={CIRCLE_PAGE}"))
                    .await
                    .context("cannot list the accounts around a deezer one");
                // a page leaves out accounts Deezer has closed, so only a missing link to the
                // next one ends the list
                let more = page.as_ref().is_ok_and(|page| page["next"].is_string());
                let page = page.map(|page| {
                    let rows = wire::rows(&page);
                    let total =
                        wire::number(&page, &["total"]).map_or(rows.len(), |all| all as usize);
                    circle_page(rows, total)
                });
                if sink.send(page).await.is_err() || !more {
                    return;
                }
            }
        });
        Ok(pages)
    }
}

#[async_trait]
impl AccountFollows for DeezerClient {
    async fn set_user_followed(&self, user_id: &str, followed: bool) -> Result<()> {
        let method = match followed {
            true => "friend.follow",
            false => "friend.unfollow",
        };
        let id = wire::numeric(user_id);
        let context = json!({ "id": user_id, "t": "profile_page" });
        let done = self
            .gw(method, json!({ "friend_id": id, "ctxt": context }))
            .await
            .context("cannot change whether the listener follows a deezer account")?;
        match done == Value::Bool(false) {
            true => bail!("deezer refused {method}"),
            false => Ok(()),
        }
    }
}

impl DeezerClient {
    /// The rows of a shelf, read from the public api when the page opened with only some of them.
    /// That api answers nothing for a private page, so the listener's own keeps the first rows.
    async fn shelf(&self, opened: &Value, user_id: &str, list: &str) -> Vec<Value> {
        let first = wire::rows(opened);
        let total = wire::number(opened, &["total"]).unwrap_or(0) as usize;
        if first.len() >= total.min(SHELF) {
            return first.to_vec();
        }
        let path = format!("/user/{}/{list}?limit={SHELF}", escape::component(user_id));
        match self.public(&path).await {
            Ok(page) if wire::rows(&page).len() > first.len() => wire::rows(&page).to_vec(),
            Ok(_) => first.to_vec(),
            Err(error) => {
                log::warn!("deezer: cannot read all {list} of an account: {error:#}");
                first.to_vec()
            }
        }
    }

    /// The songs an account liked last, the newest first. They are the end of the playlist that
    /// holds them, since the tab for them comes back empty for some accounts that have plenty.
    async fn loved(&self, user: &Value) -> Vec<Value> {
        let Some(playlist_id) = wire::id(&user["LOVEDTRACKS_ID"]) else {
            return Vec::new();
        };
        let from = async |start: usize| {
            let input = json!({ "playlist_id": playlist_id, "start": start, "nb": SHELF });
            self.gw("playlist.getSongs", input).await
        };
        let songs = async {
            let first = from(0).await?;
            let total = wire::number(&first, &["total"]).unwrap_or(0) as usize;
            match total > SHELF {
                true => from(total - SHELF).await,
                false => Ok(first),
            }
        };
        match songs.await {
            Ok(songs) => wire::rows(&songs).iter().rev().cloned().collect(),
            Err(error) => {
                log::warn!("deezer: cannot read the liked songs of an account: {error:#}");
                Vec::new()
            }
        }
    }

    /// The playlists an account made or saved, or those the page `opened` with when the rest
    /// cannot be read.
    async fn playlist_rows(&self, opened: &Value, user_id: &str) -> Vec<Value> {
        let tab = "playlists";
        match self
            .profile_page(user_id, tab, UserShelfKind::PLAYLISTS as u32)
            .await
        {
            Ok(page) => wire::rows(&page["TAB"][tab]).to_vec(),
            Err(error) => {
                log::warn!("deezer: cannot read the playlists of an account: {error:#}");
                wire::rows(opened).to_vec()
            }
        }
    }
}

fn read<T>(rows: &[Value], one: fn(&Value) -> Option<T>) -> Vec<T> {
    rows.iter().filter_map(one).collect()
}

/// Names the owner of a playlist the gateway left unnamed on its owner's own page.
fn credit(mut playlist: Playlist, who: &Contributor) -> Playlist {
    if playlist.owner.is_empty() && playlist.owner_id == who.id {
        playlist.owner.clone_from(&who.name);
    }
    playlist
}

fn circle_page(rows: &[Value], total: usize) -> Page<Follower> {
    Page {
        total: Some(total),
        items: rows
            .iter()
            .filter_map(wire::account)
            .map(|who| Follower { who, artist: None })
            .collect(),
    }
}

fn page_url(user_id: &str) -> String {
    format!(
        "https://www.deezer.com/profile/{}",
        escape::component(user_id)
    )
}
