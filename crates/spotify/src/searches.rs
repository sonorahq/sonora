use std::collections::HashMap;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::SearchHistory;
use music::{Searched, SearchedKind};

use crate::auth::sign_in_error;
use crate::feeds;
use crate::session::Session;

/// The account's recent searches, which Spotify's own apps show under the empty search field.
/// Entries the catalogue batch cannot read, such as podcasts and profiles, are left out.
pub struct RecentSearches {
    session: Session,
}

impl RecentSearches {
    pub fn new(session: Session) -> Self {
        Self { session }
    }
}

#[async_trait]
impl SearchHistory for RecentSearches {
    async fn searched(&self) -> Result<Vec<Searched>> {
        let entries = self
            .session
            .api()
            .recent_searches()
            .await
            .map_err(sign_in_error)
            .context("cannot read the recent searches")?;
        let uris = entries.iter().map(|entry| entry.uri.as_str()).collect();
        let mut cards = feeds::cards(&self.session, uris, HashMap::new(), true).await?;
        Ok(entries
            .iter()
            .filter_map(|entry| {
                let item = cards.remove(&entry.uri)?;
                Some(Searched { item, at: entry.at })
            })
            .collect())
    }

    async fn remember_searched(&self, kind: SearchedKind, id: &str) -> Result<()> {
        self.session
            .api()
            .save_recent_search(&uri(kind, id))
            .await
            .map_err(sign_in_error)
            .context("cannot add to the recent searches")
    }

    async fn forget_searched(&self, kind: SearchedKind, id: &str) -> Result<()> {
        self.session
            .api()
            .remove_recent_search(&uri(kind, id))
            .await
            .map_err(sign_in_error)
            .context("cannot remove from the recent searches")
    }
}

fn uri(kind: SearchedKind, id: &str) -> String {
    let kind = match kind {
        SearchedKind::Song => "track",
        SearchedKind::Album => "album",
        SearchedKind::Artist => "artist",
        SearchedKind::Playlist => "playlist",
    };
    format!("spotify:{kind}:{id}")
}
