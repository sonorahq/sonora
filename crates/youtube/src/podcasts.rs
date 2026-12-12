//! YouTube Music podcasts. A show is a playlist behind an `MPSP` browse id and its page lists
//! the episodes, and an episode is a video, so it plays like any song.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use music::{Album, AlbumDetail, ArtistRef, ItemId, ReleaseDate, ReleaseType, ShowAbout, Track};
use serde_json::{Value, json};
use ytmusic::nav::Nav as _;
use ytmusic::{Client, YtMusic};

use crate::wire;

/// What a show's browse id starts with, in front of its playlist id.
const SHOW: &str = "MPSP";
/// What an episode's own page starts with, in front of its video id.
const EPISODE_PAGE: &str = "MPED";
/// The `musicVideoType` a video carries when it is a podcast episode.
pub const EPISODE_TYPE: &str = "MUSIC_VIDEO_TYPE_PODCAST_EPISODE";
/// The search filter of the Podcasts chip.
const PODCASTS: &str = "EgWKAQJQAWoQEBEQEBADEAUQBBAJEAoQFQ%3D%3D";
/// The library's list of saved shows.
const LIBRARY: &str = "FEmusic_library_non_music_audio_list";
/// The most episode or library pages read before a list is taken as whole. A show page sends
/// 20 episodes, then 100 a page.
const MAX_PAGES: usize = 20;
/// The months as an episode date abbreviates them in English.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Whether `id` names a show rather than an album.
pub fn is_show(id: &str) -> bool {
    id.starts_with(SHOW)
}

/// The playlist behind the show `id`, which is what saving it rates.
pub fn playlist_id(id: &str) -> &str {
    id.strip_prefix(SHOW).unwrap_or(id)
}

/// The show `id` with every episode, newest first.
pub async fn show(api: &YtMusic, id: &str) -> Result<AlbumDetail> {
    let response = browse(api, id).await?;
    let album = show_from(id, &response).context("show page has no header")?;
    let mut tracks = episodes(&response, &album);
    let mut next = next_page(&response);
    for page in 1.. {
        let Some(token) = next else {
            break;
        };
        let more = api
            .execute("browse", Client::Music, json!({ "continuation": token }))
            .await
            .with_context(|| format!("cannot load page {} of show {id}", page + 1))?;
        tracks.extend(episodes(&more, &album));
        // a page that hands back its own token would be read forever
        next = next_page(&more).filter(|again| *again != token);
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

/// The publisher's description of the show `id`.
pub async fn about(api: &YtMusic, id: &str) -> Result<ShowAbout> {
    let response = browse(api, id).await?;
    Ok(ShowAbout {
        description: description(&response).unwrap_or_default(),
        ..ShowAbout::default()
    })
}

/// The publisher's description of the episode `video_id`, `None` for a song.
pub async fn episode_description(api: &YtMusic, video_id: &str) -> Result<Option<String>> {
    let response = browse(api, &format!("{EPISODE_PAGE}{video_id}")).await?;
    Ok(description(&response))
}

/// The shows YouTube Music finds for `query`. It goes out signed out, so it stays out of the
/// account's search history.
pub async fn search(api: &YtMusic, query: &str) -> Result<Vec<Album>> {
    let response = api
        .execute_with(
            "search",
            Client::Music,
            json!({ "query": query, "params": PODCASTS }),
            false,
        )
        .await
        .context("cannot search youtube music for podcasts")?;
    Ok(rows(&response))
}

/// The shows saved to the account's library.
pub async fn saved(api: &YtMusic) -> Result<Vec<Album>> {
    let mut response = browse(api, LIBRARY).await?;
    let mut shows = Vec::new();
    for page in 1.. {
        shows.extend(rows(&response));
        let Some(token) = crate::subscriptions::next_page(&response) else {
            break;
        };
        // a library cut short must not pass for the whole of it
        anyhow::ensure!(
            page < MAX_PAGES,
            "the saved shows run past {MAX_PAGES} pages"
        );
        response = api
            .execute("browse", Client::Music, json!({ "continuation": token }))
            .await
            .with_context(|| format!("cannot load page {} of the library shows", page + 1))?;
    }
    Ok(shows)
}

async fn browse(api: &YtMusic, id: &str) -> Result<Value> {
    api.execute("browse", Client::Music, json!({ "browseId": id }))
        .await
        .with_context(|| format!("cannot load {id}"))
}

/// The show out of its page's header.
fn show_from(id: &str, response: &Value) -> Option<Album> {
    let header = ytmusic::parse::find_renderer(response, "musicResponsiveHeaderRenderer")?;
    let publisher = header.runs(&["straplineTextOne"]).first();
    let name = publisher
        .and_then(|run| run.str_at(&["text"]))
        .unwrap_or_default();
    let thumbnails = header
        .at(&["thumbnail"])
        .map(ytmusic::parse::thumbnails)
        .unwrap_or_default();
    Some(Album {
        id: ItemId::provider(id),
        name: header.run_text(&["title"])?,
        artists: name.to_owned(),
        artist_refs: publisher
            .map(|run| ArtistRef {
                name: name.to_owned(),
                id: run
                    .str_at(&["navigationEndpoint", "browseEndpoint", "browseId"])
                    .map(ItemId::provider),
                channel: true,
            })
            .into_iter()
            .collect(),
        cover: wire::cover(&thumbnails),
        cover_large: wire::cover_large(&thumbnails),
        release_type: ReleaseType::Podcast,
        ..Album::default()
    })
}

/// The shows a search or library page lists, as list or grid rows.
fn rows(response: &Value) -> Vec<Album> {
    ["musicResponsiveListItemRenderer", "musicTwoRowItemRenderer"]
        .into_iter()
        .flat_map(|kind| ytmusic::parse::find_renderers(response, kind))
        .filter_map(show_row)
        .collect()
}

/// A show out of a search row, whose columns hold its name and publisher, or a library tile,
/// whose title and subtitle do.
fn show_row(row: &Value) -> Option<Album> {
    let id = row
        .str_at(&["navigationEndpoint", "browseEndpoint", "browseId"])
        .or_else(|| {
            row.str_at(&[
                "title",
                "runs",
                "0",
                "navigationEndpoint",
                "browseEndpoint",
                "browseId",
            ])
        })
        .filter(|id| is_show(id))?;
    let column = |index: &str| {
        row.run_text(&[
            "flexColumns",
            index,
            "musicResponsiveListItemFlexColumnRenderer",
            "text",
        ])
    };
    let publisher = column("1").or_else(|| {
        row.runs(&["subtitle"])
            .last()
            .and_then(|run| run.str_at(&["text"]))
            .map(str::to_owned)
    });
    let thumbnails = ytmusic::parse::thumbnails(row);
    Some(Album {
        id: ItemId::provider(id),
        name: column("0").or_else(|| row.run_text(&["title"]))?,
        artists: publisher.unwrap_or_default(),
        cover: wire::cover(&thumbnails),
        cover_large: wire::cover_large(&thumbnails),
        release_type: ReleaseType::Podcast,
        ..Album::default()
    })
}

/// The episodes a show page or one of its later pages lists.
fn episodes(response: &Value, show: &Album) -> Vec<Track> {
    let now = jiff::ZonedDateTime::now();
    ytmusic::parse::find_renderers(response, "musicMultiRowListItemRenderer")
        .into_iter()
        .filter_map(|row| episode(row, show, &now))
        .collect()
}

/// An episode row as a track of `show`. Its date is in English, since the client asks for it,
/// and only the latest ones say how long ago they came out.
fn episode(row: &Value, show: &Album, now: &jiff::ZonedDateTime) -> Option<Track> {
    let video_id = row.str_at(&["onTap", "watchEndpoint", "videoId"])?;
    let wide = row
        .at(&["thumbnail"])
        .map(ytmusic::parse::thumbnails)
        .unwrap_or_default();
    let credit: Arc<str> = show.artists.as_str().into();
    Some(Track {
        id: Some(music::TrackId::Provider(video_id.to_owned())),
        name: row.run_text(&["title"])?,
        playable: true,
        artists: credit.clone(),
        artist_refs: show.artist_refs.clone().into(),
        album: show.name.as_str().into(),
        album_artist: credit,
        album_id: Some(show.id.clone()),
        cover: show.cover.clone().map(Into::into),
        duration: row
            .run_text(&[
                "playbackProgress",
                "musicPlaybackProgressRenderer",
                "durationText",
            ])
            .map(|text| length(&text))
            .unwrap_or_default(),
        release_date: row
            .runs(&["subtitle"])
            .last()
            .and_then(|run| run.str_at(&["text"]))
            .and_then(|text| published(text, now)),
        meta: music::TrackMeta {
            episode: true,
            description: row
                .run_text(&["description"])
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
            wide_cover: wire::cover(&wide),
            ..music::TrackMeta::default()
        }
        .into(),
        ..Track::default()
    })
}

/// The description a show or an episode page shows under its title.
fn description(response: &Value) -> Option<String> {
    ytmusic::parse::find_renderer(response, "musicDescriptionShelfRenderer")?
        .run_text(&["description"])
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// The token of the episode list's next page. The sort chips carry reload tokens that would
/// start the list over, so only the shelf's own continuation counts.
fn next_page(response: &Value) -> Option<String> {
    ["musicShelfRenderer", "musicShelfContinuation"]
        .into_iter()
        .flat_map(|kind| ytmusic::parse::find_renderers(response, kind))
        .find_map(ytmusic::parse::shelf_continuation)
}

/// An episode length as YouTube Music spells it in English, such as `• 2 hr 30 min`.
fn length(text: &str) -> Duration {
    let words: Vec<&str> = text.split_whitespace().collect();
    let seconds = words
        .windows(2)
        .filter_map(|pair| {
            let count: u64 = pair[0].parse().ok()?;
            let unit = match pair[1].chars().next()? {
                'h' => 3600,
                'm' => 60,
                's' => 1,
                _ => return None,
            };
            Some(count * unit)
        })
        .sum();
    Duration::from_secs(seconds)
}

/// The day an episode came out, from `Dec 3`, `Dec 3, 2024` or `5h ago`. A relative age counts
/// back from `now` in its own time zone, so five hours ago can be yesterday across a clock
/// change too, and a day without a year is the latest one that is not ahead of today.
fn published(text: &str, now: &jiff::ZonedDateTime) -> Option<ReleaseDate> {
    let today = now.date();
    if let Some(ago) = text.strip_suffix(" ago") {
        let split = ago.find(|c: char| !c.is_ascii_digit())?;
        let count: i64 = ago[..split].parse().ok()?;
        let span = match &ago[split..] {
            "s" => jiff::Span::new().seconds(count),
            "m" => jiff::Span::new().minutes(count),
            "h" => jiff::Span::new().hours(count),
            "d" => jiff::Span::new().days(count),
            "w" => jiff::Span::new().weeks(count),
            _ => return None,
        };
        let day = now.checked_sub(span).ok()?.date();
        return ReleaseDate::from_parts(day.year().into(), day.month().into(), day.day().into());
    }
    let (day, year) = match text.split_once(", ") {
        Some((day, year)) => (day, Some(year.parse::<i16>().ok()?)),
        None => (text, None),
    };
    let (month, day) = day.split_once(' ')?;
    let month = MONTHS.iter().position(|name| *name == month)? as i8 + 1;
    let day: i8 = day.parse().ok()?;
    let year = year.unwrap_or_else(|| match jiff::civil::Date::new(today.year(), month, day) {
        Ok(date) if date > today => today.year() - 1,
        _ => today.year(),
    });
    ReleaseDate::from_parts(year.into(), month.into(), day.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_episode_lengths() {
        assert_eq!(length(" • 2 hr 30 min"), Duration::from_secs(9000));
        assert_eq!(length(" • 3 hr"), Duration::from_secs(10800));
        assert_eq!(length("45 min 12 sec"), Duration::from_secs(2712));
    }

    #[test]
    fn dates_episodes_without_a_year_in_the_past() {
        let today = jiff::civil::date(2026, 1, 10)
            .at(1, 0, 0, 0)
            .in_tz("UTC")
            .unwrap();
        let day = |year, month, day| ReleaseDate::from_parts(year, month, day);
        assert_eq!(published("Jan 3", &today), day(2026, 1, 3));
        assert_eq!(published("Dec 3", &today), day(2025, 12, 3));
        assert_eq!(published("Dec 3, 2023", &today), day(2023, 12, 3));
        assert_eq!(published("30m ago", &today), day(2026, 1, 10));
        assert_eq!(published("5h ago", &today), day(2026, 1, 9));
        assert_eq!(published("2d ago", &today), day(2026, 1, 8));
        assert_eq!(published("137K views", &today), None);
    }

    #[test]
    fn counts_hours_back_across_a_clock_change() {
        // the clocks go back at 02:00, so five hours before 04:30 is still the same day
        let now = jiff::civil::date(2026, 11, 1)
            .at(4, 30, 0, 0)
            .in_tz("America/New_York")
            .unwrap();
        assert_eq!(
            published("5h ago", &now),
            ReleaseDate::from_parts(2026, 11, 1)
        );
    }
}
