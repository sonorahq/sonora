use std::collections::HashSet;

use anyhow::Result;
use async_trait::async_trait;
use jiff::Timestamp;
use music::features::{UpcomingAlbum, UpcomingKind, UpcomingReleases, UpcomingSection};
use music::link::Linked;
use music::{Album, ArtistRef, ItemId, UpcomingRelease};
use spotifyapis::proto::upcoming_releases::{Prerelease, Shelf};

use crate::{auth::sign_in_error, links, session::Session, wire};

/// Spotify's album countdowns for a signed-in listener.
pub(super) struct Hub(pub(super) Session);

#[async_trait]
impl UpcomingReleases for Hub {
    async fn upcoming_releases(&self) -> Result<Vec<UpcomingSection>> {
        let shelves = self
            .0
            .api()
            .upcoming_releases()
            .await
            .map_err(sign_in_error)?;
        let now = Timestamp::now();
        Ok(shelves
            .into_iter()
            .filter_map(|shelf| {
                let kind = match shelf.id() {
                    Shelf::Personalized => UpcomingKind::ForYou,
                    Shelf::TopPresaved => UpcomingKind::TopPresaved,
                    Shelf::Unspecified => return None,
                };
                let mut seen = HashSet::new();
                let albums: Vec<_> = shelf
                    .albums
                    .into_iter()
                    .filter_map(|album| countdown(album, now))
                    .filter(|album| seen.insert(album.release.album.id.clone()))
                    .collect();
                (!albums.is_empty()).then_some(UpcomingSection { kind, albums })
            })
            .collect())
    }
}

/// Turns a countdown into a card that opens its album and omits unusable or expired entries.
fn countdown(entry: Prerelease, now: Timestamp) -> Option<UpcomingAlbum> {
    let Linked::Album(id) = links::read(&entry.album_uri)? else {
        return None;
    };
    let time = entry.release_date?;
    let release_at = Timestamp::new(time.seconds, time.nanos).ok()?;
    if release_at <= now || entry.name.trim().is_empty() {
        return None;
    }
    let artist_refs: Vec<_> = entry
        .artists
        .into_iter()
        .filter(|artist| !artist.name.is_empty())
        .map(|artist| ArtistRef {
            name: artist.name,
            id: match links::read(&artist.uri) {
                Some(Linked::Artist(id)) => Some(ItemId::provider(id)),
                _ => None,
            },
            channel: false,
        })
        .collect();
    let album = Album {
        id: ItemId::provider(id),
        name: entry.name,
        artists: wire::join_names(artist_refs.iter().map(|artist| artist.name.as_str())),
        artist_refs,
        cover: (!entry.cover_url.is_empty()).then_some(entry.cover_url),
        ..Album::default()
    };
    Some(UpcomingAlbum {
        release: UpcomingRelease {
            album,
            release_at: release_at.as_second(),
        },
        presave_count: entry
            .presave_count
            .and_then(|count| u64::try_from(count).ok()),
    })
}
