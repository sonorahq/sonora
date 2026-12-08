use std::collections::HashSet;

use anyhow::Result;
use async_trait::async_trait;
use music::escape;
use music::features::{UpcomingAlbum, UpcomingKind, UpcomingReleases, UpcomingSection};
use serde::de::IgnoredAny;

use crate::client::{AppleClient, Missing};
use crate::wire::{self, Resource};

/// The room linked by Top Pre-Adds across storefronts in Apple's Coming Soon multi-room.
const TOP_PREADDS_ROOM: &str = "/rooms/6749627417";

/// The editorial shelves that the web player's New tab draws.
const NEW_QUERY: &[(&str, &str)] = &[("name", "music"), ("platform", "web")];

#[async_trait]
impl UpcomingReleases for AppleClient {
    async fn upcoming_releases(&self) -> Result<Vec<UpcomingSection>> {
        let editorial = format!("/editorial/{}", escape::component(self.storefront()));
        let groupings = format!("{editorial}/groupings");
        let room = format!("{editorial}{TOP_PREADDS_ROOM}");
        let (groupings, top) = tokio::join!(self.get(&groupings, NEW_QUERY), self.get(&room, &[]));
        let mut failure = None;
        let mut sections = Vec::new();
        for (kind, result) in [
            (UpcomingKind::ComingSoon, groupings),
            (UpcomingKind::TopPreadded, top),
        ] {
            match result {
                Ok(body) => {
                    if let Some(section) = section(kind, &body) {
                        sections.push(section);
                    }
                }
                Err(error) if kind == UpcomingKind::TopPreadded && error.is::<Missing>() => {}
                Err(error) => {
                    log::warn!(
                        "apple: cannot read the upcoming releases section {kind:?}: {error:#}"
                    );
                    failure.get_or_insert(error);
                }
            }
        }
        match (sections.is_empty(), failure) {
            (true, Some(error)) => Err(error),
            _ => Ok(sections),
        }
    }
}

/// Reads the regional preview or the top room in Apple's original order.
fn section(kind: UpcomingKind, body: &str) -> Option<UpcomingSection> {
    let response: wire::Answer<IgnoredAny> = wire::answer(body);
    let albums = match kind {
        UpcomingKind::ComingSoon => regional_albums(&response.data),
        UpcomingKind::TopPreadded => albums(
            response
                .data
                .iter()
                .flat_map(|room| room.relationships.contents.rows()),
        ),
        _ => return None,
    };
    (!albums.is_empty()).then_some(UpcomingSection { kind, albums })
}

/// Picks the New tab shelf whose preview consists chiefly of forthcoming albums.
fn regional_albums(groupings: &[Resource<'_>]) -> Vec<UpcomingAlbum> {
    // shortcut: Apple uses the same kind for many shelves, use a dedicated identifier if it adds one.
    groupings
        .iter()
        .flat_map(|group| group.relationships.tabs.rows())
        .flat_map(|tab| tab.relationships.children.rows())
        .map(|shelf| shelf.relationships.contents.rows())
        .filter(|rows| rows.iter().all(|row| row.kind.as_str() == Some("albums")))
        .filter_map(|rows| {
            let upcoming = albums(rows.iter());
            (upcoming.len() > rows.len() / 2).then_some(upcoming)
        })
        .max_by_key(Vec::len)
        .unwrap_or_default()
}

/// Keeps each upcoming catalog album once per shelf.
fn albums<'a, 'r: 'a>(rows: impl Iterator<Item = &'a Resource<'r>>) -> Vec<UpcomingAlbum> {
    let mut seen = HashSet::new();
    rows.filter(|row| row.kind.as_str() == Some("albums"))
        .filter_map(wire::upcoming)
        .filter(|release| seen.insert(release.album.id.clone()))
        .map(|release| UpcomingAlbum {
            release,
            presave_count: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_regional_releases_without_using_the_localized_title() {
        let album = |id, date, is_prerelease| {
            json!({
                "id": id, "type": "albums",
                "attributes": {"name": id, "releaseDate": date, "isPrerelease": is_prerelease}
            })
        };
        let old = album("1", "2000-01-01", true);
        let new = album("2", "2099-01-01", true);
        let next = album("3", "2099-01-01", true);
        let mixed = json!({"relationships": {"contents": {"data": [new, {"type": "songs"}]}}});
        let released = json!({"relationships": {"contents": {"data": [old, new]}}});
        let regional = json!({
            "attributes": {"name": "Próximamente"},
            "relationships": {"contents": {"data": [new, old, next]}}
        });
        let body = json!({
            "data": [{"relationships": {"tabs": {"data": [
                {"relationships": {"children": {"data": [mixed, released, regional]}}}
            ]}}}]
        });
        let section = section(UpcomingKind::ComingSoon, &body.to_string()).unwrap();
        let ids: Vec<_> = section
            .albums
            .iter()
            .map(|album| album.release.album.id.as_str())
            .collect();
        assert_eq!(ids, ["2", "3"]);
    }
}
