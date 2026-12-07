//! The account's recent searches, the list of picked results Spotify's own apps show under the
//! empty search field. The list is read like any other through `ListReadService`, and changed
//! through the GraphQL mutations Spotify's apps use, since the playlist service refuses changes
//! to it.

use anyhow::{Context as _, Result};
use bytes::Bytes;
use reqwest::header::{self, HeaderValue};
use serde::Deserialize;

use super::linux_headers;
use super::list_read_service::{AttributeKind, ListProjection, ListQuery};
use crate::{Session, http};

const LIST: &str = "spotify:list:recent-searches:default";
/// Spotify keeps 30 entries, so one page holds the whole list.
const PAGE: i32 = 50;
const GRAPHQL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
/// The persisted document holding the `recentSearches` query and both mutations.
const DOCUMENT: &str = "167ce429fb79589360d2f75a6f63eb71a08a68c8cf833f70ec291742e01cb4cc";

/// One entry of the recent searches: the picked item's uri and when it was picked, in
/// milliseconds since the epoch.
pub struct RecentSearch {
    pub uri: String,
    pub at: Option<i64>,
}

/// What a recent searches mutation answers under its own name.
#[derive(Deserialize)]
struct Reply {
    data: Option<serde_json::Map<String, serde_json::Value>>,
}

/// The outcome of one mutation. A refusal is a `GenericError` with a message.
#[derive(Deserialize)]
struct Change {
    #[serde(rename = "__typename")]
    kind: String,
    #[serde(default)]
    message: Option<String>,
}

impl Session {
    /// The account's recent searches, newest first.
    pub async fn recent_searches(&self) -> Result<Vec<RecentSearch>> {
        let query = ListQuery {
            uri: LIST.to_owned(),
            page: Some(PAGE),
            offset: 0,
        };
        let projection = ListProjection {
            items: &[AttributeKind::Uri, AttributeKind::AddedAt],
            ..Default::default()
        };
        let (list, _) = self.get_list(&query, projection).await?;
        Ok(list
            .items
            .into_iter()
            .filter_map(|item| item.attributes)
            .filter(|entry| !entry.uri.is_empty())
            .map(|entry| RecentSearch {
                at: entry
                    .added_at
                    .map(|at| at.seconds * 1000 + i64::from(at.nanos) / 1_000_000),
                uri: entry.uri,
            })
            .collect())
    }

    /// Puts `uri` at the top of the recent searches. One listed already moves there.
    pub async fn save_recent_search(&self, uri: &str) -> Result<()> {
        self.change_recent_searches("saveRecentSearches", "saveToRecentSearches", uri)
            .await
    }

    /// Takes `uri` out of the recent searches.
    pub async fn remove_recent_search(&self, uri: &str) -> Result<()> {
        self.change_recent_searches("removeRecentSearches", "removeFromRecentSearches", uri)
            .await
    }

    async fn change_recent_searches(&self, operation: &str, field: &str, uri: &str) -> Result<()> {
        let body = serde_json::json!({
            "variables": { "uris": [uri] },
            "operationName": operation,
            "extensions": { "persistedQuery": { "version": 1, "sha256Hash": DOCUMENT } },
        });
        let mut headers = linux_headers();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        let answer = http::post_service(
            self,
            GRAPHQL,
            headers,
            Bytes::from(serde_json::to_vec(&body)?),
        )
        .await?;
        let reply: Reply =
            serde_json::from_slice(&answer).context("cannot read the recent searches answer")?;
        let change: Change = reply
            .data
            .and_then(|mut data| data.remove(field))
            .map(serde_json::from_value)
            .transpose()?
            .context("Spotify did not answer the recent searches change")?;
        anyhow::ensure!(
            change.kind != "GenericError",
            "Spotify refused the recent searches change: {}",
            change.message.unwrap_or_default()
        );
        Ok(())
    }
}
