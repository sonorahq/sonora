//! The comments under a song's video, read through the web client's watch page a page at a
//! time. A comment that links to a moment of its own video is pinned there, the way the timed
//! comments of a SoundCloud track are.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use music::{Comment, Contributor, Page, Pages};
use serde_json::{Value, json};
use ytmusic::parse::find_renderers;
use ytmusic::{Client, YtMusic};

/// How many pages of about twenty a listing reads at most.
const PAGES: usize = 50;
/// How many pages wait ahead of their reader.
const AHEAD: usize = 2;
/// Where the watch page keeps its comments.
const SECTION: &str = "comment-item-section";
/// What a comment's toolbar state says once the channel hearted it.
const HEARTED: &str = "TOOLBAR_HEART_STATE_HEARTED";

/// The comments on `video`, in the order YouTube ranks them. A video with its comments turned
/// off answers an empty listing.
pub(crate) async fn comments(api: Arc<YtMusic>, video: String) -> Result<Pages<Comment>> {
    let watch = api
        .execute("next", Client::Web, json!({ "videoId": video }))
        .await?;
    Ok(pages(api, section(&watch), video))
}

/// The replies to a comment on `video`, oldest first. `thread` is the continuation the comment
/// carried.
pub(crate) fn replies(api: Arc<YtMusic>, video: String, thread: String) -> Pages<Comment> {
    pages(api, Some(thread), video)
}

/// A listing of comments or replies from the continuation `first` on, each page asking for the
/// next with the continuation the one before it ended on.
fn pages(api: Arc<YtMusic>, first: Option<String>, video: String) -> Pages<Comment> {
    let (sink, pages) = tokio::sync::mpsc::channel(AHEAD);
    tokio::spawn(async move {
        let mut token = first;
        for _ in 0..PAGES {
            let Some(from) = token.take() else {
                return;
            };
            let answer = api
                .execute("next", Client::Web, json!({ "continuation": from }))
                .await;
            let page = match answer {
                Ok(page) => page,
                Err(error) => {
                    sink.send(Err(error)).await.ok();
                    return;
                }
            };
            token = further(&page);
            let items = read(&page, &video);
            if sink.send(Ok(Page { total: None, items })).await.is_err() {
                return;
            }
        }
    });
    pages
}

/// The continuation that opens the comments of a watch page, when they are on.
fn section(watch: &Value) -> Option<String> {
    find_renderers(watch, "itemSectionRenderer")
        .into_iter()
        .filter(|section| section["sectionIdentifier"] == SECTION)
        .flat_map(|section| rows(&section["contents"]))
        .find_map(token)
}

/// The continuation that reads the page after this one.
fn further(page: &Value) -> Option<String> {
    items(page).last().and_then(|row| token(row))
}

/// The continuation a `continuationItemRenderer` row carries, as an endpoint or behind a button.
fn token(row: &Value) -> Option<String> {
    let renderer = &row["continuationItemRenderer"];
    [
        &renderer["continuationEndpoint"]["continuationCommand"]["token"],
        &renderer["button"]["buttonRenderer"]["command"]["continuationCommand"]["token"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .map(str::to_owned)
}

/// The rows a page of comments lists, the first page or a later one.
fn items(page: &Value) -> Vec<&Value> {
    rows(&page["onResponseReceivedEndpoints"])
        .into_iter()
        .flat_map(|endpoint| {
            let reload = &endpoint["reloadContinuationItemsCommand"]["continuationItems"];
            let append = &endpoint["appendContinuationItemsAction"]["continuationItems"];
            rows(reload).into_iter().chain(rows(append))
        })
        .collect()
}

/// The comments of a page in the order it lists them. A row names its comment by key, and the
/// page's entity updates carry what the comment says. A comment's row also carries the
/// continuation of its replies, and a page of replies lists them bare.
fn read(page: &Value, video: &str) -> Vec<Comment> {
    let mutations = rows(&page["frameworkUpdates"]["entityBatchUpdate"]["mutations"]);
    let keyed = |kind: &str| -> HashMap<&str, &Value> {
        mutations
            .iter()
            .filter_map(|mutation| {
                let entity = &mutation["payload"][kind];
                entity
                    .is_object()
                    .then_some((mutation["entityKey"].as_str()?, entity))
            })
            .collect()
    };
    let entities = keyed("commentEntityPayload");
    // whether the channel hearted a comment sits apart, in its toolbar's state
    let states = keyed("engagementToolbarStateEntityPayload");
    items(page)
        .into_iter()
        .filter_map(|row| {
            let thread = &row["commentThreadRenderer"];
            let model = match thread.is_object() {
                true => &thread["commentViewModel"]["commentViewModel"],
                false => &row["commentViewModel"],
            };
            let entity = entities.get(model["commentKey"].as_str()?)?;
            let mut comment = comment(entity, video)?;
            let state = entity["properties"]["toolbarStateKey"]
                .as_str()
                .and_then(|key| states.get(key));
            if state.is_some_and(|state| state["heartState"] == HEARTED) {
                comment.artist_liked = Some(hearted_by(&entity["toolbar"]));
            }
            comment.thread = rows(&thread["replies"]["commentRepliesRenderer"]["contents"])
                .into_iter()
                .find_map(token);
            if comment.thread.is_none() {
                comment.reply_count = 0;
            }
            Some(comment)
        })
        .collect()
}

/// One comment. One with nothing to read is left out.
fn comment(entity: &Value, video: &str) -> Option<Comment> {
    let properties = &entity["properties"];
    let content = &properties["content"];
    let body = content["content"].as_str()?.trim();
    if body.is_empty() {
        return None;
    }
    let author = &entity["author"];
    let toolbar = &entity["toolbar"];
    Some(Comment {
        id: properties["commentId"].as_str()?.to_owned(),
        author: Contributor {
            id: author["channelId"].as_str().unwrap_or_default().to_owned(),
            name: author["displayName"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            avatar: author["avatarThumbnailUrl"].as_str().map(str::to_owned),
        },
        body: body.to_owned(),
        at: moment(content, video),
        posted: properties["publishedTime"].as_str().and_then(posted),
        likes: Some(
            toolbar["likeCountNotliked"]
                .as_str()
                .and_then(count)
                .unwrap_or(0),
        ),
        by_artist: author["isCreator"].as_bool().unwrap_or(false),
        reply_count: toolbar["replyCount"]
            .as_str()
            .and_then(count)
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or(0),
        ..Comment::default()
    })
}

/// The channel that hearted a comment, as its toolbar names and pictures it.
fn hearted_by(toolbar: &Value) -> Contributor {
    let tip = toolbar["heartActiveTooltip"].as_str().unwrap_or_default();
    Contributor {
        id: String::new(),
        name: tip.trim_start_matches("❤ by ").trim().to_owned(),
        avatar: toolbar["creatorThumbnailUrl"].as_str().map(str::to_owned),
    }
}

/// A count as YouTube shortens it, such as "16", "8.1K" or "1.2M". It is as rough as what was
/// shown, which is all anyone sees of it.
pub(crate) fn count(shown: &str) -> Option<u64> {
    let shown = shown.trim();
    let (number, scale) = match shown.chars().last()? {
        'K' => (&shown[..shown.len() - 1], 1_000.),
        'M' => (&shown[..shown.len() - 1], 1_000_000.),
        'B' => (&shown[..shown.len() - 1], 1_000_000_000.),
        _ => (shown, 1.),
    };
    let number: f64 = number.replace(',', "").parse().ok()?;
    Some((number * scale).round() as u64)
}

/// The first moment of its own video a comment links to.
fn moment(content: &Value, video: &str) -> Option<Duration> {
    rows(&content["commandRuns"]).into_iter().find_map(|run| {
        let watch = &run["onTap"]["innertubeCommand"]["watchEndpoint"];
        (watch["videoId"] == video)
            .then(|| watch["startTimeSeconds"].as_u64())
            .flatten()
            .map(Duration::from_secs)
    })
}

/// When a comment was written, worked out from the age YouTube shows, such as "7 years ago" or
/// "2 days ago (edited)". The web client is asked in English, so the age always reads so. It is
/// as rough as the age itself, which is all the list shows of it.
fn posted(age: &str) -> Option<i64> {
    let mut words = age.split_whitespace();
    let count: i64 = words.next()?.parse().ok()?;
    let unit = words.next()?.trim_end_matches('s');
    let seconds = match unit {
        "second" => 1,
        "minute" => 60,
        "hour" => 3_600,
        "day" => 86_400,
        "week" => 7 * 86_400,
        "month" => 30 * 86_400,
        "year" => 365 * 86_400,
        _ => return None,
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(i64::try_from(now).ok()? - count * seconds)
}

/// The elements of an array, or none.
fn rows(value: &Value) -> Vec<&Value> {
    value
        .as_array()
        .map(|rows| rows.iter().collect())
        .unwrap_or_default()
}
