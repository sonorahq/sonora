//! A track's comments: read a page at a time with their replies threaded under them, their likes
//! counted through SoundCloud's GraphQL service, and liked or written the way the web player does.
//!
//! api-v2 keeps no link from a reply to the comment it answers. Its threaded listing puts a reply
//! right after that comment at the same moment of the track, and the web player threads them by
//! that, which is what this does too, keeping to replies that name someone.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use music::{Comment, Contributor, Page, Pages};
use reqwest::Method;
use serde_json::{Value, json};

use crate::client::{PAGES, SoundCloudClient, next_href};
use crate::wire;

/// Where the web player asks GraphQL, which keeps the likes of comments.
const GRAPH: &str = "https://graph.soundcloud.com/graphql";
/// What GraphQL calls a reaction and a like among them.
const REACTION: &str = "sc:interactiontype:reaction";
const LIKE: &str = "sc:interactiontypevalue:like";
/// How many comments one GraphQL question counts the likes of.
const COUNTED: usize = 50;
/// How many pages wait ahead of their reader.
const AHEAD: usize = 1;
/// How many comments a page of the listing holds. A short page puts the first comments up
/// quickly, and the next one is read only as the listener scrolls near the end.
const COMMENT_PAGE: &str = "50";
/// How many of a track's comments its waveform carries, as many as the web player pins on it.
const WAVEFORM: &str = "200";

const COUNT_LIKES: &str = "query UserInteractions($parentUrn: String!, $interactionTypeUrn: String!, $targetUrns: [String!]!, $createdByProfileUrn: String) {
  user: userInteractions(parentUrn: $parentUrn, interactionTypeUrn: $interactionTypeUrn, targetUrns: $targetUrns) {
    interactionCounts { count interactionTypeValueUrn }
    targetUrn
    userInteraction
  }
  creator: userInteractions(parentUrn: $parentUrn, interactionTypeUrn: $interactionTypeUrn, targetUrns: $targetUrns, createdByProfileUrn: $createdByProfileUrn) {
    targetUrn
    userInteraction
  }
}";
const UPSERT: &str = "mutation UpsertInteraction($input: InteractionInput!) {
  upsertInteraction(input: $input) { targetUrn }
}";
const REMOVE: &str = "mutation RemoveInteraction($input: InteractionInput!) {
  removeInteraction(input: $input)
}";

/// The thread the last comment read belongs to: its moment and the id of the comment that
/// opened it.
type Opened = Option<(Duration, String)>;

impl SoundCloudClient {
    /// The comments on `track`, newest first, a reply after the comment it answers. `artist`
    /// is whoever uploaded it, whose likes and comments stand out.
    pub(crate) fn comment_pages(&self, track: &str, artist: Option<Contributor>) -> Pages<Comment> {
        let (sink, pages) = tokio::sync::mpsc::channel(AHEAD);
        let client = self.clone();
        let track = track.to_owned();
        tokio::spawn(async move {
            let mut artist = artist;
            let path = format!("tracks/{track}/comments");
            let query = [
                ("threaded", "1"),
                ("filter_replies", "0"),
                ("sort", "newest"),
                ("limit", COMMENT_PAGE),
                ("linked_partitioning", "1"),
            ];
            let mut answer = client.get(&path, &query).await;
            let mut opened: Opened = None;
            for _ in 0..PAGES {
                let page = match answer {
                    Ok(page) => page,
                    Err(error) => {
                        sink.send(Err(error)).await.ok();
                        return;
                    }
                };
                let next = next_href(&page);
                let mut items = wire::comments(&page);
                thread(&mut items, &mut opened);
                if let Some(artist) = &mut artist {
                    for comment in &mut items {
                        comment.by_artist = comment.author.id == artist.id;
                        // a comment of their own hands over the face their likes show with
                        if comment.by_artist && artist.avatar.is_none() {
                            artist.avatar = comment.author.avatar.clone();
                        }
                    }
                }
                if let Err(error) = client
                    .count_likes(&track, artist.as_ref(), &mut items)
                    .await
                {
                    log::warn!("soundcloud: cannot count the likes of comments: {error:#}");
                }
                client.picture(&mut artist, &mut items).await;
                let sent = sink.send(Ok(Page { total: None, items })).await;
                let Some(next) = next.filter(|_| sent.is_ok()) else {
                    return;
                };
                answer = client.get(&next, &[]).await;
            }
        });
        pages
    }

    /// The comments the web player pins along `track`'s waveform, the newest few hundred, read
    /// at once the way it reads them. Replies stay in their threads.
    pub(crate) async fn waveform_comments(&self, track: &str) -> Result<Vec<Comment>> {
        let path = format!("tracks/{track}/comments");
        let query = [
            ("threaded", "0"),
            ("filter_replies", "1"),
            ("limit", WAVEFORM),
        ];
        let page = self
            .get(&path, &query)
            .await
            .context("cannot load the waveform's comments")?;
        let mut comments = wire::comments(&page);
        comments.retain(|comment| comment.at.is_some() && !comment.body.starts_with('@'));
        Ok(comments)
    }

    /// Likes a comment on `track`, or takes the like back.
    pub(crate) async fn like_comment(&self, track: &str, comment: &str, liked: bool) -> Result<()> {
        let input = json!({
            "parentUrn": format!("soundcloud:tracks:{track}"),
            "interactionTypeUrn": REACTION,
            "interactionTypeValueUrn": LIKE,
            "targetUrn": format!("soundcloud:comments:{comment}"),
        });
        let (name, query) = match liked {
            true => ("UpsertInteraction", UPSERT),
            false => ("RemoveInteraction", REMOVE),
        };
        self.graph(name, query, json!({ "input": input })).await?;
        Ok(())
    }

    /// Leaves `body` on `track` at `at`, or as a reply to `reply_to`, which takes its moment and
    /// starts by naming whoever wrote it, as a reply on the web player does.
    pub(crate) async fn write_comment(
        &self,
        track: &str,
        body: &str,
        at: Duration,
        reply_to: Option<&Comment>,
    ) -> Result<Comment> {
        let body = body.trim();
        if body.is_empty() {
            bail!("a comment needs something to say");
        }
        let (body, at) = match reply_to {
            Some(parent) => {
                let body = match parent.mention.as_deref() {
                    Some(mention) if !body.starts_with(mention) => format!("{mention} {body}"),
                    _ => body.to_owned(),
                };
                (body, parent.at.unwrap_or(at))
            }
            None => (body.to_owned(), at),
        };
        let millis = u64::try_from(at.as_millis())
            .unwrap_or(u64::MAX)
            .to_string();
        // the web player saves a comment as form fields, its own two with no wrapper around them
        let form = [("body", body.as_str()), ("timestamp", millis.as_str())];
        let written = self
            .send_form(Method::POST, &format!("tracks/{track}/comments"), &form)
            .await
            .context("cannot leave the comment")?;
        let mut comment =
            wire::comment(&written).context("soundcloud answered without the comment")?;
        comment.parent =
            reply_to.map(|parent| parent.parent.clone().unwrap_or_else(|| parent.id.clone()));
        Ok(comment)
    }

    /// Fills in how many listeners liked each comment, whether the listener did, and whether the
    /// track's `artist` did.
    async fn count_likes(
        &self,
        track: &str,
        artist: Option<&Contributor>,
        comments: &mut [Comment],
    ) -> Result<()> {
        for chunk in comments.chunks_mut(COUNTED) {
            let targets: Vec<String> = chunk
                .iter()
                .map(|comment| format!("soundcloud:comments:{}", comment.id))
                .collect();
            let variables = json!({
                "parentUrn": format!("soundcloud:tracks:{track}"),
                "interactionTypeUrn": REACTION,
                "targetUrns": targets,
                "createdByProfileUrn": artist.map(|artist| format!("soundcloud:users:{}", artist.id)),
            });
            let answer = self
                .graph("UserInteractions", COUNT_LIKES, variables)
                .await?;
            let counted = answer["user"].as_array().cloned().unwrap_or_default();
            let hearted = answer["creator"].as_array().cloned().unwrap_or_default();
            for comment in chunk.iter_mut() {
                let target = format!("soundcloud:comments:{}", comment.id);
                let Some(row) = counted.iter().find(|row| row["targetUrn"] == target) else {
                    continue;
                };
                let likes = row["interactionCounts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|count| count["interactionTypeValueUrn"] == LIKE)
                    .and_then(|count| count["count"].as_u64())
                    .unwrap_or(0);
                comment.likes = Some(likes);
                comment.liked = row["userInteraction"] == LIKE;
                let by_artist = hearted
                    .iter()
                    .any(|row| row["targetUrn"] == target && row["userInteraction"] == LIKE);
                comment.artist_liked = artist.filter(|_| by_artist).cloned();
            }
        }
        Ok(())
    }

    /// Reads the artist's picture the first time a comment they liked needs it, and hands it to
    /// every such comment. Most tracks have none, so most never ask.
    async fn picture(&self, artist: &mut Option<Contributor>, comments: &mut [Comment]) {
        let Some(held) = artist.as_mut() else {
            return;
        };
        let liked = comments
            .iter()
            .any(|comment| comment.artist_liked.is_some());
        if liked && held.avatar.is_none() {
            match self.get(&format!("users/{}", held.id), &[]).await {
                Ok(user) => {
                    if let Some(person) = wire::person(&user) {
                        *held = person;
                    }
                }
                Err(error) => log::warn!("soundcloud: cannot read the artist's picture: {error:#}"),
            }
        }
        for comment in comments.iter_mut() {
            if comment.artist_liked.is_some() {
                comment.artist_liked = Some(held.clone());
            }
        }
    }

    /// Asks the GraphQL service `query`, and answers its `data`, or the error it gave.
    pub(crate) async fn graph(&self, name: &str, query: &str, variables: Value) -> Result<Value> {
        let body = json!({ "operationName": name, "query": query, "variables": variables });
        let answer = self.send(Method::POST, GRAPH, &[], Some(&body)).await?;
        if let Some(error) = answer["errors"]
            .as_array()
            .and_then(|errors| errors.first())
        {
            let message = error["message"].as_str().unwrap_or("an unnamed error");
            bail!("soundcloud's graphql refused {name}: {message}");
        }
        Ok(answer["data"].clone())
    }
}

/// Threads a page the way the web player does: a comment at the moment of the one before it that
/// names someone answers the comment that opened that moment's thread. `opened` carries the
/// thread over from the page before.
fn thread(comments: &mut [Comment], opened: &mut Opened) {
    for comment in comments.iter_mut() {
        let reply = comment.body.starts_with('@');
        match (comment.at, opened.as_ref()) {
            (Some(at), Some((moment, first))) if reply && at == *moment => {
                comment.parent = Some(first.clone());
            }
            (Some(at), _) => *opened = Some((at, comment.id.clone())),
            (None, _) => *opened = None,
        }
    }
}
