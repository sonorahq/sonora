use std::collections::HashSet;

use anyhow::{Context as _, Result};
use jiff::civil::Date;
use music::{Album, ArtistCatalogue, ReleaseDate};
use serde_json::json;
use ytmusic::nav::Nav as _;
use ytmusic::{Client, YtMusic};

use crate::wire;

/// What YouTube's auto-generated song descriptions put before the day a release came out. It
/// stays in English whatever language the page is asked in.
const RELEASED_ON: &str = "Released on:";

/// Every release of an artist, newest first, from the `discography` and the `albums` and `singles`
/// of their page. The discography leaves out a release whose recordings YouTube cannot play in this
/// country, while the page shows it and its music videos still play.
pub fn all(
    discography: Vec<ytmusic::Album>,
    albums: Vec<ytmusic::Album>,
    singles: Vec<ytmusic::Album>,
) -> Vec<Album> {
    let mut seen = HashSet::new();
    let mut releases: Vec<_> = discography
        .into_iter()
        .chain(albums)
        .chain(singles)
        .collect();
    releases.retain(|release| seen.insert(release.browse_id.clone()));
    music::newest_first(releases.into_iter().map(wire::album).collect())
}

/// One artist's releases from `since` onwards, and whether older ones exist. YouTube Music
/// gives a release its year alone, so each release from the year of `since` on is dated by the
/// description of its first song, newest first, until one turns out older than `since`. A
/// release whose song names no day, or a day in another year than the release's own, keeps its
/// year, which the feed leaves out.
pub async fn since(api: &YtMusic, artist_id: &str, since: Date) -> Result<(ArtistCatalogue, bool)> {
    let discography = api
        .discography(artist_id)
        .await
        .with_context(|| format!("cannot load the discography of artist {artist_id}"))?;
    let first_year = i32::from(since.year());
    let mut older = false;
    let mut albums = Vec::new();
    for release in discography {
        let (year, playlist) = (
            release.year.unwrap_or_default(),
            release.playlist_id.clone(),
        );
        if year == 0 {
            continue;
        }
        if year < first_year {
            older = true;
            break;
        }
        let mut album = wire::album(release);
        if let Some(playlist) = playlist
            && let Some(day) = released_on(api, &playlist).await?
            && day.year() == year as u32
        {
            album.release_date = Some(day);
        }
        if album
            .release_date
            .and_then(ReleaseDate::full_day)
            .is_some_and(|day| day < since)
        {
            older = true;
            break;
        }
        albums.push(album);
    }
    Ok((
        ArtistCatalogue {
            albums,
            ..ArtistCatalogue::default()
        },
        older,
    ))
}

/// The day the release behind `playlist_id` came out, from its first song's watch page. The
/// request goes out signed out, so nothing reaches the account's history.
async fn released_on(api: &YtMusic, playlist_id: &str) -> Result<Option<ReleaseDate>> {
    let watch = api
        .execute_with(
            "next",
            Client::Web,
            json!({ "playlistId": playlist_id }),
            false,
        )
        .await
        .with_context(|| format!("cannot read the first song of release {playlist_id}"))?;
    Ok(
        ytmusic::parse::find_renderer(&watch, "videoSecondaryInfoRenderer")
            .and_then(|info| info.str_at(&["attributedDescription", "content"]))
            .and_then(release_day),
    )
}

/// The release day an auto-generated song description names, if it names a whole one.
fn release_day(description: &str) -> Option<ReleaseDate> {
    description
        .lines()
        .find_map(|line| line.trim().strip_prefix(RELEASED_ON))
        .and_then(ReleaseDate::parse)
        .filter(|day| day.full_day().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_day_from_an_auto_generated_description() {
        let description = "Provided to YouTube by Universal Music Group\n\nPatient Zero · \
            Taylor Swift\n\n℗ 2026 Taylor Swift\n\nReleased on: 2026-10-16\n\nAuto-generated \
            by YouTube.";
        assert_eq!(
            release_day(description),
            ReleaseDate::from_parts(2026, 10, 16)
        );
    }

    #[test]
    fn ignores_a_description_without_a_whole_day() {
        assert_eq!(release_day("Official music video\n\nOut now"), None);
        assert_eq!(release_day("Released on: 2026"), None);
    }

    #[test]
    fn the_page_adds_the_releases_a_discography_leaves_out() {
        let release = |id: &str, year| ytmusic::Album {
            browse_id: id.into(),
            playlist_id: None,
            title: id.into(),
            artists: Vec::new(),
            kind: ytmusic::AlbumKind::Album,
            year: Some(year),
            track_count: None,
            explicit: false,
            thumbnails: Vec::new(),
        };
        let releases = all(
            vec![release("Expressions (RCA Version)", 2008)],
            vec![
                release("TRAD", 2014),
                release("Expressions (RCA Version)", 2008),
                release("Variety", 1984),
            ],
            vec![release("Watching Over You", 2021)],
        );
        let names: Vec<_> = releases.iter().map(|album| album.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Watching Over You",
                "TRAD",
                "Expressions (RCA Version)",
                "Variety"
            ]
        );
    }
}
