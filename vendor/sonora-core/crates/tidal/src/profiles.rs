//! The pages of Tidal accounts. Every account has an artist page of its own, whether or not it
//! puts out music, and that page is where Tidal keeps what the account shows and who follows it.

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::{AccountFollows, Circles, Profiles};
use music::{
    Circle, Contributor, Follower, GenreItem, ItemId, Page, Pages, Playlist, UserDetail, UserShelf,
    UserShelfKind, escape,
};
use serde_json::Value;

use crate::client::{OPENAPI, PAGES, TidalClient, WEB};
use crate::wire;

/// The most playlists one page of an account's listing holds.
const PLAYLIST_PAGE: usize = 50;

/// How an id names an account. Playlists and the session name one by its user id, while the
/// lists of who follows whom only tell its artist page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Account<'a> {
    User(&'a str),
    /// The artist page by its id, or by the account's handle with the `@` in front.
    Page(&'a str),
}

impl<'a> Account<'a> {
    fn read(id: &'a str) -> Self {
        match id.strip_prefix(wire::ACCOUNT) {
            Some(page) => Self::Page(page),
            None if id.starts_with('@') => Self::Page(id),
            None => Self::User(id),
        }
    }

    fn url(self) -> String {
        match self {
            Self::User(id) => format!("https://tidal.com/user/{}", escape::component(id)),
            Self::Page(page) => match page.strip_prefix('@') {
                Some(handle) => format!("https://tidal.com/@{}", escape::component(handle)),
                None => format!("https://tidal.com/artist/{}", escape::component(page)),
            },
        }
    }
}

#[async_trait]
impl Profiles for TidalClient {
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let page_id = self.page_id(user_id).await?;
        let (page, standing, playlists) = tokio::join!(
            self.account_page(&page_id),
            self.standing(&page_id),
            self.public_playlists(&page_id),
        );
        let page = page?;
        let standing = standing
            .inspect_err(|error| log::warn!("tidal: cannot read who follows an account: {error:#}"))
            .unwrap_or_default();
        let playlists = playlists
            .inspect_err(|error| log::warn!("tidal: no playlists of an account: {error:#}"))
            .unwrap_or_default();

        let account = &page["item"]["data"];
        let own = self.is_own(account).await;
        let who = self.who(account, user_id, wire::PORTRAIT_LARGE).await;
        let playlists = playlists
            .into_iter()
            .map(|playlist| credit(playlist, &who))
            .collect();
        let shelves = [
            UserShelf::of(
                UserShelfKind::Uploads,
                wire::uploads(&page),
                GenreItem::Track,
            ),
            UserShelf::of(UserShelfKind::Playlists, playlists, GenreItem::Playlist),
        ];
        Ok(UserDetail {
            handle: wire::text(account, "handle")
                .filter(|handle| {
                    // an account without a name is called by its handle with the `@` in front
                    let name = who.name.trim_start_matches('@');
                    handle.to_lowercase() != name.to_lowercase()
                })
                .map(str::to_owned),
            who,
            about: wire::text(&page["header"]["biography"], "text")
                .map(wire::plain_bio)
                .filter(|about| !about.is_empty()),
            url: Some(Account::read(user_id).url()),
            banner: standing.banner,
            followers: standing.followers,
            following: standing.following,
            followed: page["item"]["following"].as_bool().filter(|_| !own),
            artist: wire::puts_out_music(&page).then(|| ItemId::provider(page_id)),
            shelves: shelves.into_iter().flatten().collect(),
        })
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let found = match Account::read(user_id) {
            Account::User(id) => self.public_profile(id).await?,
            Account::Page(page) => self.account_page(page).await?["item"]["data"].take(),
        };
        Ok(self.who(&found, user_id, wire::PORTRAIT).await)
    }

    async fn artist_page(&self, user_id: &str) -> Result<Option<ItemId>> {
        let page_id = self.page_id(user_id).await?;
        let page = self.account_page(&page_id).await?;
        Ok(wire::puts_out_music(&page).then(|| ItemId::provider(page_id)))
    }
}

#[async_trait]
impl Circles for TidalClient {
    async fn circle(&self, user_id: &str, circle: Circle) -> Result<Pages<Follower>> {
        let page_id = self.page_id(user_id).await?;
        let side = match circle {
            Circle::Followers => "followers",
            Circle::Following => "following",
        };
        let path = format!(
            "/artists/{}/relationships/{side}",
            escape::component(&page_id)
        );
        let include = format!("{side},{side}.profileArt");
        let (sink, pages) = tokio::sync::mpsc::channel(1);
        let client = self.clone();
        tokio::spawn(async move {
            let mut cursor: Option<String> = None;
            for _ in 0..PAGES {
                let mut query = vec![("include", include.as_str())];
                query.extend(cursor.as_deref().map(|cursor| ("page[cursor]", cursor)));
                let answer = match client.read(OPENAPI, &path, &query).await {
                    Ok(answer) => answer,
                    Err(error) => {
                        let error = error.context("cannot list the accounts around a tidal one");
                        sink.send(Err(error)).await.ok();
                        return;
                    }
                };
                cursor = answer
                    .pointer("/links/meta/nextCursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let page = Page {
                    total: None,
                    items: wire::members(&answer),
                };
                if sink.send(Ok(page)).await.is_err() || cursor.is_none() {
                    return;
                }
            }
        });
        Ok(pages)
    }
}

#[async_trait]
impl AccountFollows for TidalClient {
    /// Following an account is following its artist page, which Tidal keeps in one list with the
    /// listener's favorite artists.
    async fn set_user_followed(&self, user_id: &str, followed: bool) -> Result<()> {
        let page_id = self.page_id(user_id).await?;
        self.favorite("artists", "artistIds", &page_id, followed)
            .await
    }
}

impl TidalClient {
    /// The name, handle and picture of the account with this user id, and the id of its artist
    /// page.
    pub(crate) async fn public_profile(&self, user_id: &str) -> Result<Value> {
        self.get_v2(&format!("/profiles/{}", escape::component(user_id)), &[])
            .await
            .context("cannot read a tidal profile")
    }

    /// Whether a profile or an artist page is the listener's own.
    async fn is_own(&self, account: &Value) -> bool {
        wire::id(&account["userId"]) == Some(self.user_id().await)
    }

    /// An account under the `id` it was asked for by. A listener who gave their profile no name is
    /// called what the app calls them everywhere else.
    async fn who(&self, account: &Value, id: &str, size: u32) -> Contributor {
        let mut who = wire::account(account, id, size);
        if wire::account_name(account).is_none() && self.is_own(account).await {
            who.name = self.listener_name().await;
        }
        who
    }

    /// The id of an account's artist page. An account named by its page already has it.
    async fn page_id(&self, user_id: &str) -> Result<String> {
        let id = match Account::read(user_id) {
            Account::User(id) => wire::id(&self.public_profile(id).await?["artistId"]),
            Account::Page(page) if page.starts_with('@') => {
                wire::id(&self.account_page(page).await?["item"]["data"]["id"])
            }
            Account::Page(page) => Some(page.to_owned()),
        };
        id.context("tidal has no page for the account")
    }

    /// An artist page as the web player lays it out, by its id or by `@` and a handle.
    async fn account_page(&self, page: &str) -> Result<Value> {
        let path = match page.strip_prefix('@') {
            Some(handle) => format!("/artist/@{}", escape::component(handle)),
            None => format!("/artist/{}", escape::component(page)),
        };
        self.get_v2(&path, &WEB)
            .await
            .context("cannot read the page of a tidal account")
    }

    /// How many follow an artist page, how many it follows and its wide picture.
    pub(crate) async fn standing(&self, artist_id: &str) -> Result<wire::Standing> {
        let path = format!("/artists/{}", escape::component(artist_id));
        let answer = self
            .read(OPENAPI, &path, &[("include", "bannerArt")])
            .await?;
        Ok(wire::standing(&answer))
    }

    /// The playlists an account shows on its page, as many as a profile holds.
    async fn public_playlists(&self, page_id: &str) -> Result<Vec<Playlist>> {
        let listener = self.user_id().await;
        let limit = PLAYLIST_PAGE.to_string();
        let mut playlists = Vec::new();
        for offset in (0..UserShelfKind::PLAYLISTS).step_by(PLAYLIST_PAGE) {
            let offset = offset.to_string();
            let mut query = WEB.to_vec();
            query.extend([
                ("artistId", page_id),
                ("limit", limit.as_str()),
                ("offset", offset.as_str()),
            ]);
            let answer = self
                .get_v2("/artist/ARTIST_PUBLIC_PLAYLIST/view-all", &query)
                .await?;
            let cards = wire::items(&answer);
            playlists.extend(
                cards
                    .iter()
                    .filter_map(|card| wire::playlist(card.get("data")?, &listener)),
            );
            if cards.len() < PLAYLIST_PAGE {
                break;
            }
        }
        Ok(playlists)
    }
}

/// Names `who` on a playlist Tidal left unnamed on the page of the account that made it.
fn credit(mut playlist: Playlist, who: &Contributor) -> Playlist {
    if playlist.owner.is_empty() {
        playlist.owner.clone_from(&who.name);
    }
    playlist
}

#[cfg(test)]
mod tests {
    use super::Account;

    #[test]
    fn an_account_is_named_by_its_user_id_its_page_or_its_handle() {
        assert_eq!(Account::read("42"), Account::User("42"));
        assert_eq!(Account::read("artist:7"), Account::Page("7"));
        assert_eq!(Account::read("@someone"), Account::Page("@someone"));
    }
}
