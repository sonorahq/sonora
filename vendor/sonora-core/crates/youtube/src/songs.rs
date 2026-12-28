//! The song lists YouTube Music makes itself: the audio of an album and the ranked songs of an
//! artist. Their pages come without the header `YtMusic::playlist` insists on, so they are read
//! here.

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use ytmusic::nav::Nav as _;
use ytmusic::{Client, Track, TrackKind, YtMusic, parse};

/// Bounds the pages read of one list. A page holds a hundred songs.
const MAX_PAGES: usize = 50;

/// Every song on the list `playlist_id`. One YouTube cannot play in this country is left out, and
/// a list with nothing but such songs is empty.
pub(crate) async fn listed(api: &YtMusic, playlist_id: &str) -> Result<Vec<Track>> {
    let page = api
        .execute(
            "browse",
            Client::Music,
            json!({ "browseId": format!("VL{playlist_id}") }),
        )
        .await
        .with_context(|| format!("cannot read the songs of {playlist_id}"))?;
    let (mut songs, mut next) = first_page(&page);
    for _ in 1..MAX_PAGES {
        let Some(token) = next.take() else {
            break;
        };
        let page = api
            .playlist_continuation(&token)
            .await
            .with_context(|| format!("cannot read more songs of {playlist_id}"))?;
        songs.extend(page.tracks);
        next = page.continuation;
    }
    Ok(songs)
}

/// The songs on the first page of a list and the token of the page after it.
fn first_page(page: &Value) -> (Vec<Track>, Option<String>) {
    let Some(shelf) = parse::find_renderer(page, "musicPlaylistShelfRenderer") else {
        return (Vec::new(), None);
    };
    let songs = shelf
        .items(&["contents"])
        .iter()
        .filter_map(parse::list_item_track)
        .collect();
    let next = parse::shelf_continuation(shelf).or_else(|| {
        parse::find_renderer(shelf, "continuationItemRenderer")?
            .str_at(&["continuationEndpoint", "continuationCommand", "token"])
            .map(str::to_owned)
    });
    (songs, next)
}

/// Whether an album lists `track` as a music video that plays here.
pub(crate) fn plays_as_video(track: &Track) -> bool {
    track.is_video() && track.available
}

/// Puts the recordings on the audio list of an album in the place of the music videos its page
/// shows for them. A video whose recording is not on the list stays.
pub(crate) fn take_recordings(tracks: &mut [Track], mut recordings: Vec<Track>) {
    recordings.retain(|recording| {
        !recording.is_video()
            && recording.available
            && tracks
                .iter()
                .all(|track| track.video_id != recording.video_id)
    });
    for track in tracks.iter_mut().filter(|track| plays_as_video(track)) {
        let Some(at) = recordings
            .iter()
            .position(|recording| recording.title == track.title)
        else {
            continue;
        };
        let recording = recordings.remove(at);
        track.video_id = recording.video_id;
        track.duration = recording.duration.or(track.duration);
        track.kind = TrackKind::Song;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of an album or of its audio list, greyed out when YouTube cannot play it here.
    fn row(id: &str, title: &str, kind: &str, greyed: bool) -> Value {
        let mut row = json!({
            "playlistItemData": { "videoId": id },
            "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{
                "text": title,
                "navigationEndpoint": { "watchEndpoint": {
                    "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": {
                        "musicVideoType": format!("MUSIC_VIDEO_TYPE_{kind}")
                    } }
                } }
            }] } } }]
        });
        if greyed {
            row["musicItemRendererDisplayPolicy"] =
                json!("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT");
        }
        json!({ "musicResponsiveListItemRenderer": row })
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks
            .iter()
            .filter_map(|track| track.video_id.as_deref())
            .collect()
    }

    /// The list has no header, and its last row asks for the page after it.
    #[test]
    fn reads_a_list_without_a_header() {
        let page = json!({ "contents": { "musicPlaylistShelfRenderer": { "contents": [
            row("song", "Homesick", "ATV", false),
            { "continuationItemRenderer": { "continuationEndpoint": {
                "continuationCommand": { "token": "more" }
            } } }
        ] } } });
        let (songs, next) = first_page(&page);
        assert_eq!(ids(&songs), ["song"]);
        assert_eq!(next.as_deref(), Some("more"));
        assert!(first_page(&json!({ "contents": {} })).0.is_empty());
    }

    /// Songs of one name keep their order, and a video whose recording is missing stays.
    #[test]
    fn recordings_take_the_place_of_music_videos() {
        let tracks = |rows: Vec<Value>| -> Vec<Track> {
            rows.iter().filter_map(parse::list_item_track).collect()
        };
        let mut album = tracks(vec![
            row("video-1", "Intro", "OMV", false),
            row("song-2", "Intro", "ATV", false),
            row("video-3", "Intro", "OMV", false),
            row("video-4", "Only filmed", "OMV", false),
            row("grey-5", "Blocked", "OMV", true),
        ]);
        take_recordings(
            &mut album,
            tracks(vec![
                row("song-1", "Intro", "ATV", false),
                row("song-2", "Intro", "ATV", false),
                row("song-3", "Intro", "ATV", false),
            ]),
        );
        assert_eq!(
            ids(&album),
            ["song-1", "song-2", "song-3", "video-4", "grey-5"]
        );
        let videos: Vec<bool> = album.iter().map(plays_as_video).collect();
        assert_eq!(videos, [false, false, false, true, false]);
    }
}
