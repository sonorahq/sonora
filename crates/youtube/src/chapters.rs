//! The chapters a publisher marks in a YouTube video. Only the web client's watch page lists
//! them, on the seek bar's markers, and YouTube Music's own client leaves them out.

use std::time::Duration;

use anyhow::{Context as _, Result};
use music::Chapter;
use serde_json::{Value, json};
use ytmusic::nav::Nav as _;
use ytmusic::{Client, YtMusic};

/// The chapters of `video_id` in order, empty where the publisher marked none. It goes out
/// signed out, so reading them leaves no trace in the account's history.
pub async fn chapters(api: &YtMusic, video_id: &str) -> Result<Vec<Chapter>> {
    let next = api
        .execute_with("next", Client::Web, json!({ "videoId": video_id }), false)
        .await
        .with_context(|| format!("cannot read the chapters of {video_id}"))?;
    let starts = starts(&next);
    if starts.is_empty() {
        return Ok(Vec::new());
    }
    let player = api
        .player_response(video_id, Client::Music)
        .await
        .with_context(|| format!("cannot read the length of {video_id}"))?;
    let length = player
        .str_at(&["videoDetails", "lengthSeconds"])
        .and_then(|seconds| seconds.parse().ok())
        .map(Duration::from_secs)
        .with_context(|| {
            format!("youtube gave no length for {video_id}, so its last chapter has no end")
        })?;
    Ok(split(starts, length))
}

/// Every marked chapter's title and start, in order.
fn starts(next: &Value) -> Vec<(String, Duration)> {
    ytmusic::parse::find_renderers(next, "chapterRenderer")
        .into_iter()
        .filter_map(|chapter| {
            let title = chapter.run_text(&["title"])?;
            let start = chapter.at(&["timeRangeStartMillis"])?.as_u64()?;
            Some((title, Duration::from_millis(start)))
        })
        .collect()
}

/// The chapters a video `length` long splits into, each ending where the next starts.
fn split(starts: Vec<(String, Duration)>, length: Duration) -> Vec<Chapter> {
    let ends: Vec<Duration> = starts
        .iter()
        .skip(1)
        .map(|(_, start)| *start)
        .chain([length])
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .map(|((title, start), end)| Chapter { title, start, end })
        .filter(|chapter| chapter.end > chapter.start)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_each_chapter_where_the_next_starts() {
        let secs = Duration::from_secs;
        let chapters = split(
            vec![("Intro".into(), secs(0)), ("Talk".into(), secs(60))],
            secs(300),
        );
        assert_eq!(chapters.len(), 2);
        assert_eq!((chapters[0].start, chapters[0].end), (secs(0), secs(60)));
        assert_eq!((chapters[1].start, chapters[1].end), (secs(60), secs(300)));
    }
}
