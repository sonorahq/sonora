//! Apple Podcasts, read through the same web token as the music catalog. Its catalog lives on
//! its own gateway, and an episode is a plain audio file on the publisher's host, so it plays
//! with no license at all.
//!
//! A show and an episode carry catalog ids that look like any album or song's, so the ids
//! Sonora keeps for them are marked with the kind Apple gives them.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use music::{
    Album, AlbumDetail, ArtistRef, ItemId, PodcastChart, ReleaseDate, ReleaseType, ShowAbout,
    Track, TrackId, escape,
};
use serde_json::Value;

use crate::client::AppleClient;
use crate::wire;

/// What a show's id starts with, in front of its catalog id.
const SHOW: &str = "podcast:";
/// What an episode's id starts with, in front of its catalog id.
const EPISODE: &str = "episode:";
/// The most episodes Apple sends a page.
const PAGE: &str = "100";
/// How many shows a search or a chart lists.
const HITS: &str = "25";
/// The account's followed shows.
const LIBRARY: &str = "/me/library/podcasts";
/// The most followed shows Apple sends a page.
const LIBRARY_PAGE: &str = "60";
/// What a `next` link starts with in front of the path the gateway takes.
const VERSION: &str = "/v1";

/// Whether `id` names a show rather than an album.
pub fn is_show(id: &str) -> bool {
    id.starts_with(SHOW)
}

/// Whether `id` names an episode rather than a song.
pub fn is_episode(id: &str) -> bool {
    id.starts_with(EPISODE)
}

/// The show `id` with every episode, newest first.
pub async fn show(client: &AppleClient, id: &str) -> Result<AlbumDetail> {
    let catalog = catalog_id(id, SHOW)?;
    let gateway = client.podcasts();
    let body = gateway
        .get(&gateway.catalog(&format!("/podcasts/{catalog}")), &[])
        .await?;
    let read: Value = serde_json::from_str(&body).context("cannot read the apple show")?;
    let album = read
        .pointer("/data/0")
        .and_then(show_from)
        .context("apple podcasts has no such show")?;
    let mut tracks = Vec::new();
    let path = gateway.catalog(&format!("/podcasts/{catalog}/episodes"));
    let mut offset = String::from("0");
    loop {
        let body = gateway
            .get(&path, &[("limit", PAGE), ("offset", &offset)])
            .await?;
        let read: Value = serde_json::from_str(&body).context("cannot read the apple episodes")?;
        tracks.extend(
            read["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| episode_from(row, &album)),
        );
        match read["next"].as_str().and_then(next_offset) {
            Some(next) if further(&offset, &next) => offset = next,
            _ => break,
        }
    }
    Ok(AlbumDetail {
        album: Album {
            track_count: u32::try_from(tracks.len()).unwrap_or(u32::MAX),
            ..album
        },
        tracks,
        release_at: None,
    })
}

/// The episode `id` as a track of its show.
pub async fn episode(client: &AppleClient, id: &str) -> Result<Track> {
    let (row, show) = read_episode(client, id).await?;
    episode_from(&row, &show).context("cannot read the apple episode")
}

/// Where the audio of the episode `id` is, and how long it lasts.
pub async fn asset(client: &AppleClient, id: &str) -> Result<(String, Option<Duration>)> {
    let (row, _) = read_episode(client, id).await?;
    let attributes = &row["attributes"];
    let Some(url) = attributes["assetUrl"]
        .as_str()
        .filter(|url| !url.is_empty())
    else {
        bail!("apple podcasts has no audio for episode {id}");
    };
    Ok((url.to_owned(), duration(attributes)))
}

/// The publisher's description of the show `id`.
pub async fn about(client: &AppleClient, id: &str) -> Result<ShowAbout> {
    let catalog = catalog_id(id, SHOW)?;
    let gateway = client.podcasts();
    let body = gateway
        .get(&gateway.catalog(&format!("/podcasts/{catalog}")), &[])
        .await?;
    let read: Value = serde_json::from_str(&body).context("cannot read the apple show")?;
    let attributes = &read["data"][0]["attributes"];
    Ok(ShowAbout {
        description: description(attributes).unwrap_or_default(),
        topics: strings(&attributes["genreNames"]),
        ..ShowAbout::default()
    })
}

/// The publisher's description of the episode `id`, `None` for a song.
pub async fn episode_description(client: &AppleClient, id: &str) -> Result<Option<String>> {
    if !is_episode(id) {
        return Ok(None);
    }
    let (row, _) = read_episode(client, id).await?;
    Ok(description(&row["attributes"]))
}

/// The shows Apple Podcasts finds for `query`.
pub async fn search(client: &AppleClient, query: &str) -> Result<Vec<Album>> {
    let gateway = client.podcasts();
    let body = gateway
        .get(
            &gateway.catalog("/search"),
            &[("term", query), ("types", "podcasts"), ("limit", HITS)],
        )
        .await?;
    let read: Value = serde_json::from_str(&body).context("cannot read the apple search")?;
    Ok(shows(&read["results"]["podcasts"]["data"]))
}

/// The shows the account follows, every page of them, each under its catalog id.
pub async fn saved(client: &AppleClient) -> Result<Vec<Album>> {
    let gateway = client.podcasts();
    let mut found = Vec::new();
    let mut body = gateway
        .get(LIBRARY, &[("limit", LIBRARY_PAGE), ("include", "catalog")])
        .await
        .context("cannot read the followed shows")?;
    // An offset past the end makes the library fail outright, so only the link Apple hands out
    // is followed, and never the same one twice.
    let mut seen = Vec::new();
    loop {
        let read: Value = serde_json::from_str(&body).context("cannot read the followed shows")?;
        found.extend(
            read["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(followed),
        );
        let Some(next) = read["next"]
            .as_str()
            .and_then(|next| next.strip_prefix(VERSION))
            .filter(|next| !seen.iter().any(|seen| seen == next))
            .map(str::to_owned)
        else {
            break;
        };
        body = gateway
            .get(&next, &[])
            .await
            .context("cannot read the followed shows")?;
        seen.push(next);
    }
    Ok(found)
}

/// Follows or stops following the show `id`.
pub async fn set_saved(client: &AppleClient, id: &str, saved: bool) -> Result<()> {
    let catalog = catalog_id(id, SHOW)?;
    let gateway = client.podcasts();
    // the web player follows a show at its own place in the podcast library
    let path = format!("{LIBRARY}/{catalog}");
    match saved {
        true => gateway.post(&path, &[], None).await.map(|_| ()),
        false => gateway.delete(&path, &[]).await,
    }
    .with_context(|| format!("cannot change whether the show {id} is followed"))
}

/// The storefront's top shows.
pub async fn charts(client: &AppleClient) -> Result<Vec<PodcastChart>> {
    let gateway = client.podcasts();
    let body = gateway
        .get(
            &gateway.catalog("/charts"),
            &[("types", "podcasts"), ("limit", HITS)],
        )
        .await?;
    let read: Value = serde_json::from_str(&body).context("cannot read the apple charts")?;
    Ok(read["results"]["podcasts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|chart| PodcastChart {
            title: chart["name"].as_str().unwrap_or_default().to_owned(),
            shows: shows(&chart["data"]),
        })
        .filter(|chart| !chart.shows.is_empty())
        .collect())
}

/// Reads the numeric show and optional episode from an Apple Podcasts link.
pub(super) fn linked(show: &str, episode: Option<String>) -> Option<music::link::Linked> {
    use music::link::Linked;
    let valid = |id: &str| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
    let show = show.strip_prefix("id").filter(|id| valid(id))?;
    match episode {
        Some(id) if valid(&id) => Some(Linked::Track(format!("{EPISODE}{id}"))),
        Some(_) => None,
        None => Some(Linked::Album(format!("{SHOW}{show}"))),
    }
}

/// The share link of the show `id`. An episode's link names its show as well, which its id
/// alone does not, so an episode has none.
pub fn share_url(storefront: &str, id: &str) -> Option<String> {
    let show = id.strip_prefix(SHOW)?;
    Some(format!(
        "https://podcasts.apple.com/{}/podcast/id{}",
        escape::component(storefront),
        escape::component(show)
    ))
}

/// The episode row and its show, read in one request.
async fn read_episode(client: &AppleClient, id: &str) -> Result<(Value, Album)> {
    let catalog = catalog_id(id, EPISODE)?;
    let gateway = client.podcasts();
    let body = gateway
        .get(
            &gateway.catalog(&format!("/podcast-episodes/{catalog}")),
            &[("include", "podcast")],
        )
        .await?;
    let mut read: Value = serde_json::from_str(&body).context("cannot read the apple episode")?;
    let row = read
        .pointer_mut("/data/0")
        .map(Value::take)
        .context("apple podcasts has no such episode")?;
    let show = row
        .pointer("/relationships/podcast/data/0")
        .and_then(show_from)
        .unwrap_or_else(|| Album {
            artists: row["attributes"]["artistName"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            release_type: ReleaseType::Podcast,
            ..Album::default()
        });
    Ok((row, show))
}

/// The catalog id inside a show or episode id, escaped for a path.
fn catalog_id<'a>(id: &'a str, kind: &str) -> Result<&'a str> {
    id.strip_prefix(kind)
        .filter(|catalog| catalog.bytes().all(|byte| byte.is_ascii_digit()))
        .with_context(|| format!("{id} is no apple podcast id"))
}

/// The offset a `next` link asks for.
fn next_offset(next: &str) -> Option<String> {
    let (_, query) = next.split_once('?')?;
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("offset="))
        .map(str::to_owned)
}

/// Whether a page's `next` offset moves on, which keeps a listing that repeats itself from
/// being read forever.
fn further(offset: &str, next: &str) -> bool {
    match (offset.parse::<u64>(), next.parse::<u64>()) {
        (Ok(offset), Ok(next)) => next > offset,
        _ => false,
    }
}

/// A followed show under its catalog id. A library row may carry a library id of its own,
/// which the podcast catalog does not know, so the catalog copy or the catalog id it plays as
/// is what names it.
fn followed(row: &Value) -> Option<Album> {
    if let Some(catalog) = row.pointer("/relationships/catalog/data/0") {
        return show_from(catalog);
    }
    let id = row
        .pointer("/attributes/playParams/catalogId")
        .and_then(Value::as_str)
        .or_else(|| row["id"].as_str())
        .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))?;
    let mut row = row.clone();
    row["id"] = Value::from(id);
    show_from(&row)
}

fn shows(rows: &Value) -> Vec<Album> {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter_map(show_from)
        .collect()
}

/// A show out of a `podcasts` resource.
fn show_from(row: &Value) -> Option<Album> {
    let attributes = &row["attributes"];
    let publisher = attributes["artistName"].as_str().unwrap_or_default();
    let artwork = attributes["artwork"]["url"].as_str();
    Some(Album {
        id: ItemId::provider(format!("{SHOW}{}", row["id"].as_str()?)),
        name: attributes["name"].as_str()?.to_owned(),
        artists: publisher.to_owned(),
        artist_refs: vec![ArtistRef {
            name: publisher.to_owned(),
            id: None,
            channel: false,
        }],
        cover: artwork.map(|url| wire::sized(url, wire::ART, wire::ART)),
        cover_large: artwork.map(|url| wire::sized(url, wire::HERO, wire::HERO)),
        release_type: ReleaseType::Podcast,
        track_count: attributes["trackCount"]
            .as_u64()
            .and_then(|count| u32::try_from(count).ok())
            .unwrap_or_default(),
        copyrights: attributes["copyright"]
            .as_str()
            .map(|text| vec![text.to_owned()])
            .unwrap_or_default(),
        ..Album::default()
    })
}

/// An episode out of a `podcast-episodes` resource, as a track of `show`.
fn episode_from(row: &Value, show: &Album) -> Option<Track> {
    let attributes = &row["attributes"];
    let credit = match show.artists.is_empty() {
        true => attributes["artistName"].as_str().unwrap_or_default(),
        false => show.artists.as_str(),
    };
    let credit: std::sync::Arc<str> = credit.into();
    Some(Track {
        id: Some(TrackId::Provider(format!(
            "{EPISODE}{}",
            row["id"].as_str()?
        ))),
        name: attributes["name"].as_str()?.to_owned(),
        playable: attributes["assetUrl"]
            .as_str()
            .is_some_and(|url| !url.is_empty()),
        artists: credit.clone(),
        album: show.name.as_str().into(),
        album_artist: credit,
        album_id: (!show.id.as_str().is_empty()).then(|| show.id.clone()),
        cover: attributes["artwork"]["url"]
            .as_str()
            .map(|url| wire::sized(url, wire::ART, wire::ART))
            .or_else(|| show.cover.clone())
            .map(Into::into),
        duration: duration(attributes).unwrap_or_default(),
        release_date: attributes["releaseDateTime"]
            .as_str()
            .and_then(ReleaseDate::parse),
        explicit: attributes["contentRating"].as_str() == Some("explicit"),
        track_number: attributes["episodeNumber"]
            .as_u64()
            .and_then(|number| u32::try_from(number).ok())
            .unwrap_or_default(),
        meta: music::TrackMeta {
            episode: true,
            description: description(attributes),
            ..music::TrackMeta::default()
        }
        .into(),
        ..Track::default()
    })
}

fn duration(attributes: &Value) -> Option<Duration> {
    attributes["durationInMilliseconds"]
        .as_u64()
        .map(Duration::from_millis)
}

/// Prefer the full description when it has text after removing editorial markup.
fn description(attributes: &Value) -> Option<String> {
    let description = &attributes["description"];
    ["standard", "short"]
        .into_iter()
        .filter_map(|kind| description[kind].as_str())
        .map(editorial_text)
        .find(|text| !text.is_empty())
}

/// Keep paragraph boundaries and decode entities after tags so escaped text stays literal.
fn editorial_text(mut rest: &str) -> String {
    let mut plain = String::new();
    while let Some((before, after)) = rest.split_once('<') {
        plain.push_str(before);
        rest = after;
        let Some((tag, tail)) = after.split_once('>') else {
            plain.push('<');
            break;
        };
        let name = tag
            .trim_start_matches('/')
            .split([' ', '/'])
            .next()
            .unwrap_or_default();
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) || tag.contains('<') {
            plain.push('<');
            continue;
        }
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "p" | "br" | "li" | "div"
        ) && !plain.ends_with('\n')
        {
            plain.push('\n');
        }
        rest = tail;
    }
    plain.push_str(rest);
    escape::unescape(&plain).trim().to_owned()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_preserve_literal_angles_and_paragraphs() {
        let notes = serde_json::json!({"description": {"standard": "<p>A &amp; <b>B</b></p><p>&lt;i&gt; 2 < 3</p>"}});
        assert_eq!(description(&notes).as_deref(), Some("A & B\n<i> 2 < 3"));
        assert_eq!(editorial_text("unfinished <tag"), "unfinished <tag");
    }

    #[test]
    fn reads_the_offset_of_the_next_page() {
        assert_eq!(
            next_offset("/v1/catalog/es/podcasts/1/episodes?offset=100").as_deref(),
            Some("100")
        );
        assert_eq!(next_offset("/v1/catalog/es/podcasts/1/episodes"), None);
    }

    #[test]
    fn names_a_followed_show_by_its_catalog_id() {
        let row = serde_json::json!({
            "id": "l.AbCd",
            "type": "library-podcasts",
            "attributes": { "name": "Show", "playParams": { "catalogId": "1501968107" } },
        });
        let show = followed(&row).expect("a followed show");
        assert_eq!(show.id.as_str(), "podcast:1501968107");
        let bare = serde_json::json!({ "id": "l.AbCd", "attributes": { "name": "Show" } });
        assert!(followed(&bare).is_none());
    }

    #[test]
    fn stops_paging_when_the_offset_does_not_move_on() {
        assert!(further("0", "100"));
        assert!(!further("100", "100"));
        assert!(!further("100", "x"));
    }

    #[test]
    fn refuses_an_id_of_another_kind() {
        assert_eq!(
            catalog_id("podcast:1501968107", SHOW).ok(),
            Some("1501968107")
        );
        assert!(catalog_id("episode:1", SHOW).is_err());
        assert!(catalog_id("podcast:../me", SHOW).is_err());
    }
}
