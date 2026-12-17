//! Spotify podcasts, listed as releases of the podcast type. A show is an album whose id is the
//! show's URI and an episode a track whose id is the episode's URI, so the album page, the
//! library and the queue take them as they are. Only this crate reads either id.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use spotifyapis::id::base62;
use spotifyapis::proto::collection::CollectionItem;
use spotifyapis::proto::extended_metadata::{
    DisplaySegments, Episode as EpisodeMessage, ExtensionKind, ImageGroup, PodcastRating,
    PodcastTopics, Show as ShowMessage, VisualIdentity,
};

use crate::session::Session;
use crate::{collection, wire};
use music::{Album, AlbumDetail, Chapter, ItemId, ReleaseType, ShowAbout, Track, TrackId};

pub(crate) use spotifyapis::id::EPISODE_PREFIX;
pub(crate) const SHOW_PREFIX: &str = "spotify:show:";
/// The collection set the followed shows are kept in.
pub(crate) const SHOWS: &str = "show";
/// Shows are large, a long-running one lists thousands of episodes.
const SHOW_BATCH: usize = 50;
const UNKNOWN: &str = "Unknown";

/// Whether an album id names a show rather than an album.
pub(crate) fn is_show(id: &str) -> bool {
    id.starts_with(SHOW_PREFIX)
}

/// Whether a track id names an episode rather than a song.
pub(crate) fn is_episode(id: &str) -> bool {
    id.starts_with(EPISODE_PREFIX)
}

/// The followed shows, newest follow first, as podcast releases.
pub(super) async fn saved_shows(session: &Session) -> Result<Vec<Album>> {
    let items = collection::saved_items(session, SHOWS, SHOW_PREFIX).await?;
    hydrate_saved_shows(session, items).await
}

/// Reads the shows behind followed collection items and applies their follow dates.
pub(super) async fn hydrate_saved_shows(
    session: &Session,
    items: Vec<CollectionItem>,
) -> Result<Vec<Album>> {
    let uris: Vec<String> = items.iter().map(|item| item.uri.clone()).collect();
    let mut known = collection::project(
        session,
        &uris,
        ExtensionKind::ShowV4,
        SHOW_BATCH,
        |uri, show: ShowMessage| Some(show_from(uri, &show)),
    )
    .await
    .context("cannot read show metadata")?;
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let mut show = known.remove(&item.uri)?;
            show.added_at = item.added_at.map(i64::from);
            Some(show)
        })
        .collect())
}

/// Reads the show alone, without its episodes.
pub(super) async fn show_only(session: &Session, uri: &str) -> Result<Album> {
    Ok(read_show(session, uri).await?.0)
}

/// Loads a show with every episode Spotify has published, newest first. Episodes scheduled for
/// later are listed by the show before their metadata exists, and are left out.
pub(super) async fn show(session: &Session, uri: &str) -> Result<AlbumDetail> {
    let (album, episodes) = read_show(session, uri).await?;
    let tracks = episodes_of(session, &album, &episodes).await?;
    Ok(AlbumDetail {
        album,
        tracks,
        release_at: None,
    })
}

/// The show's episodes alone, newest first.
pub(super) async fn show_episodes(session: &Session, uri: &str) -> Result<Vec<Track>> {
    let (album, episodes) = read_show(session, uri).await?;
    episodes_of(session, &album, &episodes).await
}

/// Reads episodes by their URIs, keyed by URI, each credited to its own show. A batch that
/// fails only leaves its own episodes out, so the batches read before it stay.
pub(super) async fn episodes(
    session: &Session,
    uris: &[String],
) -> Result<std::collections::HashMap<String, Track>> {
    let kind = ExtensionKind::EpisodeV4;
    collection::project_batch(
        session,
        uris,
        std::slice::from_ref(&kind),
        collection::BATCH,
        true,
        |data, uri| {
            let episode: EpisodeMessage = collection::take(data, kind, uri)?;
            Some(episode_from(uri, &episode, None))
        },
    )
    .await
    .context("cannot read episode metadata")
}

/// The Top and Trending podcast charts of the account's market.
pub(super) async fn charts(session: &Session) -> Result<Vec<music::PodcastChart>> {
    use spotifyapis::proto::podcast_charts::ChartKind;
    let (top, trending) = tokio::join!(
        session.api().podcast_chart(ChartKind::Top),
        session.api().podcast_chart(ChartKind::Trending),
    );
    let charts = [top, trending]
        .into_iter()
        .filter_map(|chart| {
            chart
                .inspect_err(|error| log::warn!("spotify: cannot read a podcast chart: {error:#}"))
                .ok()
        })
        .map(|chart| music::PodcastChart {
            title: chart
                .header
                .and_then(|header| header.text)
                .and_then(|text| text.title)
                .unwrap_or_default(),
            shows: chart.body.into_iter().filter_map(chart_show).collect(),
        })
        .filter(|chart| !chart.shows.is_empty())
        .collect::<Vec<_>>();
    anyhow::ensure!(!charts.is_empty(), "cannot read the podcast charts");
    Ok(charts)
}

/// A chart row as a podcast, when it names a show.
fn chart_show(row: spotifyapis::proto::podcast_charts::Row) -> Option<Album> {
    let uri = row.metadata?.uri.filter(|uri| is_show(uri))?;
    let text = row.text.unwrap_or_default();
    let cover = row
        .images
        .and_then(|images| images.main)
        .and_then(|image| image.uri);
    Some(Album {
        id: ItemId::provider(&uri),
        name: text.title.unwrap_or_default(),
        artists: text.subtitle.unwrap_or_default(),
        cover_large: cover.clone(),
        cover,
        release_type: ReleaseType::Podcast,
        ..Default::default()
    })
}

/// The description, rating and topics of a show's page.
pub(super) async fn about(session: &Session, uri: &str) -> Result<ShowAbout> {
    let kinds = [
        ExtensionKind::ShowV4,
        ExtensionKind::PodcastRating,
        ExtensionKind::PodcastTopics,
    ];
    let mut data = collection::extended_batch(session, &[(uri, &kinds[..])])
        .await
        .context("cannot read the show's page")?;
    let mut take = |kind| data.remove(&(kind, uri.to_owned()));
    let show: Option<ShowMessage> = take(ExtensionKind::ShowV4).and_then(|data| data.decode().ok());
    let rating = take(ExtensionKind::PodcastRating)
        .and_then(|data| data.decode::<PodcastRating>().ok())
        .and_then(|rating| rating.rating);
    let topics: Option<PodcastTopics> =
        take(ExtensionKind::PodcastTopics).and_then(|data| data.decode().ok());
    let (description, italics) = show
        .and_then(|show| show.description)
        .as_deref()
        .map(music::escape::editorial_marked)
        .unwrap_or_default();
    Ok(ShowAbout {
        description,
        italics,
        rating: rating
            .as_ref()
            .and_then(|rating| rating.average)
            .filter(|average| *average > 0.)
            .map(|average| average as f32),
        ratings: rating
            .and_then(|rating| rating.count)
            .and_then(|count| u64::try_from(count).ok())
            .unwrap_or_default(),
        topics: topics
            .into_iter()
            .flat_map(|topics| topics.topics)
            .filter_map(|topic| topic.title.filter(|title| !title.is_empty()))
            .collect(),
    })
}

/// The publisher's description of an episode, `None` for a song.
pub(super) async fn description(session: &Session, track_id: &str) -> Result<Option<String>> {
    if !is_episode(track_id) {
        return Ok(None);
    }
    let mut read = collection::project(
        session,
        std::slice::from_ref(&track_id.to_owned()),
        ExtensionKind::EpisodeV4,
        1,
        |_, episode: EpisodeMessage| Some(episode.description),
    )
    .await
    .context("cannot read the episode")?;
    Ok(read
        .remove(track_id)
        .flatten()
        .as_deref()
        .map(music::escape::editorial_text)
        .filter(|description| !description.is_empty()))
}

/// The chapters the publisher marked in an episode, in order. Empty for a song.
pub(super) async fn chapters(session: &Session, track_id: &str) -> Result<Vec<Chapter>> {
    if !is_episode(track_id) {
        return Ok(Vec::new());
    }
    let mut read = collection::project(
        session,
        std::slice::from_ref(&track_id.to_owned()),
        ExtensionKind::DisplaySegments,
        1,
        |_, segments: DisplaySegments| Some(chapters_from(&segments)),
    )
    .await
    .context("cannot read episode chapters")?;
    Ok(read.remove(track_id).unwrap_or_default())
}

/// The titled segments of an episode as chapters, each starting where Spotify seeks to.
fn chapters_from(segments: &DisplaySegments) -> Vec<Chapter> {
    let millis = |ms: Option<i32>| {
        Duration::from_millis(u64::try_from(ms.unwrap_or_default()).unwrap_or_default())
    };
    segments
        .segments
        .iter()
        .filter_map(|segment| {
            Some(Chapter {
                title: non_empty(segment.title.as_deref())?.to_owned(),
                start: millis(segment.seek_start_ms),
                end: millis(segment.seek_stop_ms),
            })
        })
        .filter(|chapter| chapter.end > chapter.start)
        .collect()
}

/// The show and the URIs of its episodes, in the show's order.
async fn read_show(session: &Session, uri: &str) -> Result<(Album, Vec<String>)> {
    let mut read = collection::project(
        session,
        std::slice::from_ref(&uri.to_owned()),
        ExtensionKind::ShowV4,
        1,
        |uri, show: ShowMessage| {
            let episodes = show
                .episode
                .iter()
                .filter_map(|episode| base62(episode.gid.as_ref()?))
                .map(|id| format!("{EPISODE_PREFIX}{id}"))
                .collect::<Vec<_>>();
            Some((show_from(uri, &show), episodes))
        },
    )
    .await
    .context("cannot read show metadata")?;
    read.remove(uri).context("Spotify has no such show")
}

/// Reads the episodes and credits each to `show`.
async fn episodes_of(session: &Session, show: &Album, uris: &[String]) -> Result<Vec<Track>> {
    let (known, wide) = tokio::join!(
        collection::project(
            session,
            uris,
            ExtensionKind::EpisodeV4,
            collection::BATCH,
            |uri, episode: EpisodeMessage| Some(episode_from(uri, &episode, Some(show))),
        ),
        collection::project(
            session,
            uris,
            ExtensionKind::VisualIdentity,
            collection::BATCH,
            |_, identity: VisualIdentity| wide_cover(&identity),
        ),
    );
    let mut known = known.context("cannot read episode metadata")?;
    let mut wide = wide
        .inspect_err(|error| log::warn!("spotify: cannot read episode pictures: {error:#}"))
        .unwrap_or_default();
    Ok(uris
        .iter()
        .filter_map(|uri| {
            let mut track = known.remove(uri)?;
            if let Some(cover) = wide.remove(uri) {
                track.meta.edit(|meta| meta.wide_cover = Some(cover));
            }
            Some(track)
        })
        .collect())
}

/// The 16:9 picture of an episode at its default size, or the nearest one there is.
fn wide_cover(identity: &VisualIdentity) -> Option<String> {
    const DEFAULT: i32 = 2;
    identity
        .sixteen_by_nine_cover_image
        .as_ref()?
        .instances
        .iter()
        .filter_map(|instance| Some((instance.size, &instance.flat_file.as_ref()?.cdn_url)))
        .filter(|(_, url)| !url.is_empty())
        .min_by_key(|(size, _)| (size - DEFAULT).abs())
        .map(|(_, url)| url.clone())
}

/// How far the account got through every episode it started, keyed by episode URI. A page that
/// fails after earlier ones were read keeps those points and reports the listing incomplete.
pub(super) async fn resume_points(session: &Session) -> Result<music::features::ResumeListing> {
    use spotifyapis::proto::herodotus::{ListCurrentStatesRequest, Progress};
    let api = session.api();
    let mut found = std::collections::HashMap::new();
    let mut complete = true;
    let mut token = String::new();
    // every page is read, since an episode left unread would lose its place, and a token that
    // comes back is the one guard against a listing that never ends
    let mut seen = std::collections::HashSet::new();
    loop {
        let page = match api
            .resume_points(&ListCurrentStatesRequest {
                user_id: api.username().to_owned(),
                page_size: 100,
                page_token: std::mem::take(&mut token),
                filter: String::new(),
            })
            .await
            .context("cannot read the resume points")
        {
            Ok(page) => page,
            Err(error) if !seen.is_empty() => {
                log::warn!("spotify: partial resume points: {error:#}");
                complete = false;
                break;
            }
            Err(error) => return Err(error),
        };
        for state in page.current_states {
            let progress = state
                .resume_point_revisions
                .iter()
                .max_by_key(|revision| revision.update_time.as_ref().map(|time| time.seconds))
                .and_then(|revision| revision.snapshot.as_ref()?.progress.clone());
            let progress = match progress {
                Some(Progress::Position(at)) => music::EpisodeProgress::At(Duration::from_secs(
                    u64::try_from(at.seconds).unwrap_or_default(),
                )),
                Some(Progress::Started(_) | Progress::UnmarkedAsFinished(_)) => {
                    music::EpisodeProgress::Started
                }
                Some(Progress::Finished(_) | Progress::MarkedAsFinished(_)) => {
                    music::EpisodeProgress::Finished
                }
                None => continue,
            };
            found.insert(state.uri, progress);
        }
        if page.next_page_token.is_empty() {
            break;
        }
        if !seen.insert(page.next_page_token.clone()) {
            complete = false;
            break;
        }
        token = page.next_page_token;
    }
    Ok(music::features::ResumeListing {
        points: found,
        complete,
    })
}

/// A show as a podcast release, credited to its publisher.
fn show_from(uri: &str, show: &ShowMessage) -> Album {
    let publisher = non_empty(show.publisher.as_deref()).unwrap_or_default();
    Album {
        id: ItemId::provider(uri),
        name: non_empty(show.name.as_deref())
            .unwrap_or(UNKNOWN)
            .to_owned(),
        artists: publisher.to_owned(),
        cover: cover(show.cover_image.as_ref(), false),
        cover_large: cover(show.cover_image.as_ref(), true),
        release_type: ReleaseType::Podcast,
        track_count: u32::try_from(show.episode.len()).unwrap_or(u32::MAX),
        copyrights: show
            .copyright
            .iter()
            .filter_map(|copyright| {
                let text = non_empty(copyright.text.as_deref())?;
                Some(wire::copyright(copyright.r#type == Some(0), text))
            })
            .collect(),
        ..Album::default()
    }
}

/// An episode as a track of `show`, or of the show the episode names when it is read alone.
fn episode_from(uri: &str, episode: &EpisodeMessage, show: Option<&Album>) -> Track {
    let named = episode.show.as_ref();
    let show_name = show
        .map(|show| show.name.as_str())
        .or_else(|| named.and_then(|show| non_empty(show.name.as_deref())))
        .unwrap_or_default();
    let show_id = show.map(|show| show.id.clone()).or_else(|| {
        let id = base62(named?.gid.as_ref()?)?;
        Some(ItemId::provider(format!("{SHOW_PREFIX}{id}")))
    });
    let credit: Arc<str> = show
        .map(|show| show.artists.as_str())
        .filter(|publisher| !publisher.is_empty())
        .unwrap_or(show_name)
        .into();
    let date = episode.publish_time.as_ref();
    Track {
        id: Some(TrackId::Provider(uri.to_owned())),
        name: non_empty(episode.name.as_deref())
            .unwrap_or(UNKNOWN)
            .to_owned(),
        playable: !episode.audio.is_empty(),
        artists: credit.clone(),
        album: show_name.into(),
        album_artist: credit,
        album_id: show_id,
        cover: cover(episode.cover_image.as_ref(), false)
            .or_else(|| show.and_then(|show| show.cover.clone()))
            .map(Into::into),
        duration: Duration::from_millis(
            u64::try_from(episode.duration_ms.unwrap_or_default()).unwrap_or_default(),
        ),
        release_date: date
            .and_then(|date| music::ReleaseDate::from_parts(date.year(), date.month(), date.day())),
        explicit: episode.explicit.unwrap_or_default(),
        track_number: episode
            .number
            .and_then(|number| u32::try_from(number).ok())
            .unwrap_or_default(),
        meta: music::TrackMeta {
            episode: true,
            description: episode
                .description
                .as_deref()
                .map(music::escape::editorial_text)
                .filter(|text| !text.is_empty()),
            ..music::TrackMeta::default()
        }
        .into(),
        ..Track::default()
    }
}

/// The smallest or the largest image of a group, as an image URL.
fn cover(group: Option<&ImageGroup>, large: bool) -> Option<String> {
    let images = group?.image.iter().filter(|image| image.file_id.is_some());
    let image = match large {
        true => images.max_by_key(|image| wire::image_width(image)),
        false => images.min_by_key(|image| image.width()),
    }?;
    wire::image_url(image.file_id())
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use spotifyapis::proto::extended_metadata::MetadataPayload;

    use super::*;

    #[test]
    fn an_episode_reads_its_number_and_zigzag_date_as_spotify_sends_them() {
        // what Spotify sent for #2594 of The Joe Rogan Experience, trimmed to the fields read
        // here: its date, 2026-12-09 18:00, as zigzag sint32s, and its number as a plain varint
        let mut bytes = vec![0x12, 0x03, b'E', b'p', b'.'];
        bytes.extend([
            0x92, 0x04, 0x09, 0x08, 0xd4, 0x1f, 0x10, 0x18, 0x18, 0x12, 0x20, 0x24,
        ]);
        bytes.extend([0xc8, 0x05, 0xa2, 0x14]);
        let episode: EpisodeMessage = MetadataPayload::from_bytes(bytes.into()).decode().unwrap();
        let show = Album {
            id: ItemId::provider("spotify:show:4rOoJ6Egrf8K2IrywzwOMk"),
            name: "The Joe Rogan Experience".into(),
            artists: "Joe Rogan".into(),
            ..Album::default()
        };
        let track = episode_from(
            "spotify:episode:16npgLIrE5Pg55gCe4dIMs",
            &episode,
            Some(&show),
        );
        assert_eq!(track.track_number, 2594);
        assert_eq!(
            track.release_date,
            music::ReleaseDate::from_parts(2026, 12, 9)
        );
        assert_eq!(&*track.album, "The Joe Rogan Experience");
        assert_eq!(&*track.artists, "Joe Rogan");
        assert_eq!(track.album_id, Some(show.id));
    }
}
