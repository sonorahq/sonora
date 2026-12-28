//! The pages of Apple Music accounts, which Apple calls social profiles. Apple hands the web
//! player who an account is and the playlists it shares. Who follows whom, what an account is
//! listening to and following one all need a request signed by Apple's own apps, so none of that
//! is here.

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::Profiles;
use music::{Contributor, GenreItem, Playlist, UserDetail, UserShelf, UserShelfKind, escape};

use crate::client::AppleClient;
use crate::wire;

/// The most playlists of an account Apple answers one request with.
const PLAYLIST_PAGE: usize = 50;
/// What a handle nobody goes by fails with, since Apple answers it with an empty list.
const MISSING: &str = "apple music has no such profile";

#[async_trait]
impl Profiles for AppleClient {
    /// An account that keeps its page private comes back without its playlists.
    async fn user(&self, user_id: &str) -> Result<UserDetail> {
        let limit = PLAYLIST_PAGE.to_string();
        let body = self
            .social_profile(
                user_id,
                &[
                    ("extend", "followState"),
                    ("include", "shared-playlists"),
                    ("limit[shared-playlists]", &limit),
                    ("extend[playlists]", "trackCount"),
                ],
            )
            .await?;
        let answered: wire::Answer = wire::answer(&body);
        let found = answered.data.first().context(MISSING)?;
        let who = wire::account(found).context(MISSING)?;

        let rows = found.relationships.shared_playlists.rows();
        let mut playlists: Vec<Playlist> = rows.iter().filter_map(wire::playlist).collect();
        if let (PLAYLIST_PAGE, Some(id)) = (rows.len(), found.id.as_str()) {
            match self.more_playlists(id).await {
                Ok(more) => playlists.extend(more),
                Err(error) => {
                    log::warn!("apple: cannot read all playlists of a profile: {error:#}")
                }
            }
        }
        Ok(UserDetail {
            handle: Some(who.id.clone())
                .filter(|handle| handle.to_lowercase() != who.name.to_lowercase()),
            url: found
                .attributes
                .as_ref()
                .and_then(|attributes| wire::text(&attributes.url)),
            followed: wire::followed(found),
            shelves: UserShelf::of(UserShelfKind::Playlists, playlists, GenreItem::Playlist)
                .into_iter()
                .collect(),
            who,
            ..UserDetail::default()
        })
    }

    async fn account(&self, user_id: &str) -> Result<Contributor> {
        let body = self.social_profile(user_id, &[]).await?;
        let answered: wire::Answer = wire::answer(&body);
        answered
            .data
            .first()
            .and_then(wire::account)
            .context(MISSING)
    }
}

impl AppleClient {
    /// The profile that goes by `handle`, spelled the way Apple spells it, since a lookup in
    /// another case finds nobody.
    async fn social_profile(&self, handle: &str, query: &[(&str, &str)]) -> Result<String> {
        let mut asked = vec![("filter[handle]", handle)];
        asked.extend_from_slice(query);
        self.get(&self.social(), &asked)
            .await
            .context("cannot read an apple music profile")
    }

    /// The playlists of the profile `id` past its first page, as many as a page of ours lists.
    async fn more_playlists(&self, id: &str) -> Result<Vec<Playlist>> {
        let path = format!(
            "{}/{}/shared-playlists",
            self.social(),
            escape::component(id)
        );
        let limit = PLAYLIST_PAGE.to_string();
        let mut playlists = Vec::new();
        for offset in (PLAYLIST_PAGE..UserShelfKind::PLAYLISTS).step_by(PLAYLIST_PAGE) {
            let offset = offset.to_string();
            let query = [
                ("limit", limit.as_str()),
                ("offset", offset.as_str()),
                ("extend", "trackCount"),
            ];
            let body = self.get(&path, &query).await?;
            let answered: wire::Answer = wire::answer(&body);
            playlists.extend(answered.data.iter().filter_map(wire::playlist));
            if answered.data.len() < PLAYLIST_PAGE {
                break;
            }
        }
        Ok(playlists)
    }

    /// Where Apple keeps the profiles, as seen from the listener's storefront.
    fn social(&self) -> String {
        format!(
            "/social/{}/social-profiles",
            escape::component(self.storefront())
        )
    }
}
