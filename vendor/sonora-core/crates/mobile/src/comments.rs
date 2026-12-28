//! The comments on one song, as an object the app holds while it shows them. It reads them a page
//! at a time, keeps what it read and takes in what the listener writes, likes and deletes.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use logic::comments::{Discussion, said, turns};
use music::features::{CommentLikes, CommentWriting, Comments};
use music::{Comment, Engagement, Pages};
use tokio::runtime::Handle;

use crate::session::{Accounts, Signed};
use crate::song::{Person, features_of, opens_people, person};
use crate::{CoreError, NotSignedIn, answered};

/// How many comments a read brings at the least. Replies fill a page too, so it may take a few.
const FEW: usize = 3;
/// How many pages it reads at the most to find them.
const PAGES: usize = 3;

/// One comment or reply.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongComment {
    pub id: String,
    pub author: Person,
    /// What it says. A reply is without the mention of whom it answers.
    pub body: String,
    /// The moment of the song it was left at.
    pub at_ms: Option<u64>,
    /// When it was written, in seconds since 1970. Some services tell only roughly.
    pub posted: Option<i64>,
    pub likes: Option<u64>,
    /// Whether the listener likes it.
    pub liked: bool,
    /// The song's artist, when they like it.
    pub artist_liked: Option<Person>,
    /// Whether the song's artist wrote it.
    pub by_artist: bool,
    /// The comment it answers, for a reply.
    pub parent: Option<String>,
    /// Whether the listener wrote it and can delete it.
    pub mine: bool,
}

/// A comment and what was answered to it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CommentThread {
    pub comment: SongComment,
    /// The replies read so far, oldest first.
    pub replies: Vec<SongComment>,
    /// How many there are, as far as anyone can tell yet.
    pub reply_count: u32,
    /// Whether `more_replies` brings some that are not read yet. A service that lists the replies
    /// among the comments never needs it.
    pub more_replies: bool,
}

/// The comments on a song as far as they are read.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct CommentSheet {
    /// In the order the service ranks them, with what the listener just wrote first.
    pub threads: Vec<CommentThread>,
    /// Whether the first page was read, so an empty sheet means that nobody commented.
    pub read: bool,
    /// Whether `more` brings further ones.
    pub more: bool,
    /// How many comments the song has, replies included. Known once `song_notes` was asked.
    pub count: Option<u64>,
    /// Whether whoever uploaded the song turned its comments off, so nobody can write one. Known
    /// once `song_notes` was asked.
    pub closed: bool,
}

/// A comment left at a moment of the song.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct TimedComment {
    pub comment: SongComment,
    pub at_ms: u64,
    /// While which stretch of the song it is up, as playback passes it. The stretches never overlap.
    /// Where comments crowd some are passed over, and those have none.
    pub shown_from_ms: Option<u64>,
    pub shown_until_ms: Option<u64>,
}

/// How far a listing is read.
#[derive(Default)]
enum Listing {
    #[default]
    Unread,
    Open(Pages<Comment>),
    Ended,
}

/// What is read, which the app can look at while more is on its way.
#[derive(Default)]
struct Held {
    discussion: Discussion,
    read: bool,
    ended: bool,
    /// The replies that are read apart, by the comment they answer.
    answers: HashMap<String, Answers>,
    /// Counts the times the listing was started over, so replies asked for before are left out.
    round: u64,
    /// Counts what the listener wrote, took off and liked, so a listing asked for before leaves it be.
    changes: u64,
    /// The likes on their way, by comment.
    likes: HashMap<String, Liking>,
}

/// The changes of one like that the service has not answered yet.
struct Liking {
    /// How the comment stands for the service.
    known: bool,
    waiting: usize,
}

impl Held {
    /// Shows a like before the service has it, and answers whether that changes anything.
    fn like(&mut self, id: &str, liked: bool) -> bool {
        let changed = self.discussion.like(id, liked);
        if changed {
            let liking = self.likes.entry(id.to_owned());
            liking
                .or_insert(Liking {
                    known: !liked,
                    waiting: 0,
                })
                .waiting += 1;
        }
        changed
    }

    /// Takes in how the service answered a like, `taken` being what it has now unless it refused.
    /// After the last answer the comment stands as the service has it.
    fn liked(&mut self, id: &str, taken: Option<bool>) {
        let Some(liking) = self.likes.get_mut(id) else {
            return;
        };
        if let Some(taken) = taken {
            liking.known = taken;
            self.changes += 1;
        }
        liking.waiting -= 1;
        if liking.waiting == 0 {
            let known = liking.known;
            self.likes.remove(id);
            self.discussion.like(id, known);
        }
    }
}

#[derive(Clone, Default)]
struct Answers {
    listing: Arc<tokio::sync::Mutex<Listing>>,
    ended: bool,
}

/// Reads the next page of `listing`, which `open` starts, and answers nothing once it has ended. A
/// first page that fails can be asked for again. Any later one ends the listing, and what was read
/// stays.
async fn next(
    listing: &mut Listing,
    open: impl Future<Output = Result<Pages<Comment>>>,
) -> Result<Option<Vec<Comment>>> {
    let (mut pages, first) = match std::mem::take(listing) {
        Listing::Unread => (open.await?, true),
        Listing::Open(pages) => (pages, false),
        Listing::Ended => {
            *listing = Listing::Ended;
            return Ok(None);
        }
    };
    match pages.recv().await {
        Some(Ok(page)) => {
            *listing = Listing::Open(pages);
            Ok(Some(page.items))
        }
        Some(Err(error)) if first => Err(error),
        ended => {
            if let Some(Err(error)) = ended {
                log::warn!("comments: cannot read more: {error:#}");
            }
            *listing = Listing::Ended;
            Ok(None)
        }
    }
}

/// The comments on one song. The calls that only look answer at once with what is read, and the
/// others ask the service.
#[derive(uniffi::Object)]
pub struct SongComments {
    runtime: Handle,
    accounts: Arc<Accounts>,
    slug: String,
    id: String,
    /// The profile that opened the comments. Nothing is written as another one.
    me: Option<String>,
    /// Whether the listener can write comments, and whether every author has an artist page.
    writes: bool,
    opens: bool,
    held: Mutex<Held>,
    listing: tokio::sync::Mutex<Listing>,
    /// Whether the comments the service pins along the song are in.
    pinned: tokio::sync::Mutex<bool>,
    writing: tokio::sync::Mutex<()>,
    /// Held while a like changes, so two changes of one comment reach the service in their order.
    liking: tokio::sync::Mutex<()>,
}

impl SongComments {
    pub(crate) fn new(
        runtime: &Handle,
        accounts: &Arc<Accounts>,
        slug: &str,
        signed: &Signed,
        id: &str,
    ) -> Self {
        Self {
            runtime: runtime.clone(),
            accounts: accounts.clone(),
            slug: slug.to_owned(),
            id: id.to_owned(),
            me: signed.account.profile.clone(),
            writes: features_of(signed, id).comment_writing,
            opens: opens_people(signed),
            held: Mutex::default(),
            listing: tokio::sync::Mutex::default(),
            pinned: tokio::sync::Mutex::default(),
            writing: tokio::sync::Mutex::default(),
            liking: tokio::sync::Mutex::default(),
        }
    }

    /// Takes in what the service counted for the song.
    pub(crate) fn counted(&self, engagement: &Engagement) {
        self.held().discussion.counted(engagement);
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `work` to its end on the core's own runtime, even when the app stops waiting for it.
    async fn run<T, F>(self: &Arc<Self>, work: impl FnOnce(Arc<Self>) -> F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        answered(self.runtime.spawn(work(self.clone()))).await
    }

    /// The session of the account the comments were opened with, which a new one may have taken
    /// the place of since.
    async fn session(&self) -> Result<Arc<Signed>> {
        let signed = self.accounts.arrived(&self.slug).await?;
        match signed.account.profile == self.me {
            true => Ok(signed),
            false => Err(NotSignedIn.into()),
        }
    }

    /// The song as its service listed it, whose artists tell whose comments stand out.
    async fn track(&self, signed: &Signed) -> Result<music::Track> {
        let known = self
            .accounts
            .pooled(&self.slug, std::slice::from_ref(&self.id))
            .pop();
        match known {
            Some(track) => Ok(track),
            None => signed.api.track(&self.id).await,
        }
    }

    async fn open(&self) -> Result<Pages<Comment>> {
        let signed = self.session().await?;
        let service = reading(&signed)?;
        service.comments(&self.track(&signed).await?).await
    }

    /// Reads on until a few more comments are in or the listing ends.
    async fn read_on(&self, listing: &mut Listing) -> Result<()> {
        let before = self.held().discussion.comments().len();
        for _ in 0..PAGES {
            let page = next(listing, self.open()).await?;
            let mut held = self.held();
            held.read = true;
            held.ended = page.is_none();
            let Some(page) = page else {
                break;
            };
            held.discussion.admit(page);
            if held.discussion.comments().len() >= before + FEW {
                break;
            }
        }
        Ok(())
    }

    async fn read_answers(&self, id: &str) -> Result<()> {
        let (thread, answers, round) = {
            let mut held = self.held();
            let comment = held.discussion.find(id).context("the comment is gone")?;
            let Some(thread) = comment.thread.clone() else {
                return Ok(());
            };
            let answers = held.answers.entry(id.to_owned()).or_default().clone();
            (thread, answers, held.round)
        };
        let Ok(mut listing) = answers.listing.try_lock() else {
            // They are on their way already.
            drop(answers.listing.lock().await);
            return Ok(());
        };
        let open = async {
            let signed = self.session().await?;
            reading(&signed)?.comment_replies(&self.id, &thread).await
        };
        let mut page = next(&mut listing, open).await?;
        // A page may come without any reply the app can read while more follow.
        for _ in 1..PAGES {
            if page.as_ref().is_none_or(|page| !page.is_empty()) {
                break;
            }
            let opened = async { Err(anyhow::anyhow!("the replies are open already")) };
            page = next(&mut listing, opened).await?;
        }
        let mut held = self.held();
        if held.round != round {
            return Ok(());
        }
        match page {
            Some(page) => held.discussion.admit_replies(id, page),
            None => held.answers.entry(id.to_owned()).or_default().ended = true,
        }
        Ok(())
    }

    fn comment(&self, held: &Held, comment: &Comment, answered: Option<&Comment>) -> SongComment {
        let mine = self.writes
            && !held.discussion.closed()
            && !comment.author.id.is_empty()
            && self.me.as_ref() == Some(&comment.author.id);
        SongComment {
            id: comment.id.clone(),
            author: person(&comment.author, self.opens),
            body: said(comment, answered).to_owned(),
            at_ms: comment.at.map(|at| at.as_millis() as u64),
            posted: comment.posted,
            likes: comment.likes,
            liked: comment.liked,
            artist_liked: comment
                .artist_liked
                .as_ref()
                .map(|artist| person(artist, self.opens)),
            by_artist: comment.by_artist,
            parent: comment.parent.clone(),
            mine,
        }
    }

    /// The comment `id` with whoever it answers left out of what it says.
    fn found(&self, held: &Held, id: &str) -> Option<SongComment> {
        let comment = held.discussion.find(id)?;
        let answered = comment.parent.as_ref();
        let answered = answered.and_then(|parent| held.discussion.find(parent));
        Some(self.comment(held, comment, answered))
    }

    fn thread(&self, held: &Held, comment: &Comment) -> CommentThread {
        let replies = held.discussion.replies(&comment.id);
        let ended = || {
            let answers = held.answers.get(&comment.id);
            answers.is_some_and(|answers| answers.ended)
        };
        CommentThread {
            comment: self.comment(held, comment, None),
            replies: replies
                .iter()
                .map(|reply| self.comment(held, reply, Some(comment)))
                .collect(),
            reply_count: held.discussion.reply_count(comment) as u32,
            more_replies: comment.thread.is_some()
                && replies.len() < comment.reply_count
                && !ended(),
        }
    }
}

fn reading(signed: &Signed) -> Result<Arc<dyn Comments>> {
    signed
        .features
        .get()
        .context("the service keeps no comments")
}

#[uniffi::export]
impl SongComments {
    /// The comments as far as they are read.
    pub fn sheet(&self) -> CommentSheet {
        let held = self.held();
        let discussion = &held.discussion;
        CommentSheet {
            threads: discussion
                .comments()
                .iter()
                .map(|comment| self.thread(&held, comment))
                .collect(),
            read: held.read,
            more: !held.ended,
            count: discussion.count(),
            closed: discussion.closed(),
        }
    }

    /// Reads the first comments, or the next ones after those that are in. Asked while a read is on
    /// its way, it waits for that one.
    pub async fn more(self: Arc<Self>) -> Result<CommentSheet, CoreError> {
        self.run(|own| async move {
            match own.listing.try_lock() {
                Ok(mut listing) => own.read_on(&mut listing).await?,
                Err(_) => drop(own.listing.lock().await),
            }
            Ok(own.sheet())
        })
        .await
    }

    /// Reads the comments from their start again. The ones on show stay until the new ones are in,
    /// and when that fails.
    pub async fn reload(self: Arc<Self>) -> Result<CommentSheet, CoreError> {
        self.run(|own| async move {
            let mut listing = own.listing.lock().await;
            let mut anew;
            loop {
                let before = own.held().changes;
                anew = Listing::Unread;
                let first = next(&mut anew, own.open()).await?;
                let mut held = own.held();
                // What was written meanwhile may be missing from this page, and what was deleted in it.
                if held.changes != before {
                    continue;
                }
                held.discussion.restart();
                held.answers.clear();
                held.round += 1;
                held.read = true;
                held.ended = first.is_none();
                held.discussion.admit(first.unwrap_or_default());
                break;
            }
            *listing = anew;
            if own.held().discussion.comments().len() < FEW {
                own.read_on(&mut listing).await?;
            }
            drop(listing);
            *own.pinned.lock().await = false;
            Ok(own.sheet())
        })
        .await
    }

    /// Reads the replies to a comment whose thread has `more_replies`, the first of them or the
    /// next.
    pub async fn more_replies(
        self: Arc<Self>,
        comment_id: String,
    ) -> Result<CommentThread, CoreError> {
        self.run(|own| async move {
            own.read_answers(&comment_id).await?;
            let held = own.held();
            let comment = held.discussion.find(&comment_id);
            Ok(own.thread(&held, comment.context("the comment is gone")?))
        })
        .await
    }

    /// The comments left at a moment of the song, in the song's order, as far as they are read:
    /// the ones the service pins along the song once `read_timed` brought them, and until then, or
    /// where it pins none, those of the sheet.
    pub fn timed(&self) -> Vec<TimedComment> {
        let length = self
            .accounts
            .pooled(&self.slug, std::slice::from_ref(&self.id))
            .pop()
            .map(|track| track.duration)
            .filter(|length| !length.is_zero())
            .unwrap_or(Duration::MAX);
        let held = self.held();
        let timed = held.discussion.timed();
        let mut shown: Vec<TimedComment> = timed
            .iter()
            .map(|comment| TimedComment {
                comment: self.comment(&held, comment, None),
                at_ms: comment.at.unwrap_or_default().as_millis() as u64,
                shown_from_ms: None,
                shown_until_ms: None,
            })
            .collect();
        for turn in turns(timed, length) {
            let comment = &mut shown[turn.comment];
            comment.shown_from_ms = Some(turn.from.as_millis() as u64);
            comment.shown_until_ms = Some(turn.until.as_millis() as u64);
        }
        shown
    }

    /// Reads the comments the service pins along the song, which it lists apart from the sheet, for
    /// the faces under a waveform. On a service that pins none it reads nothing.
    pub async fn read_timed(self: Arc<Self>) -> Result<Vec<TimedComment>, CoreError> {
        self.run(|own| async move {
            let mut pinned = own.pinned.lock().await;
            if !*pinned {
                let signed = own.session().await?;
                let track = own.track(&signed).await?;
                if let Some(timed) = reading(&signed)?.timed_comments(&track).await? {
                    own.held().discussion.pin(timed);
                }
                *pinned = true;
            }
            drop(pinned);
            Ok(own.timed())
        })
        .await
    }

    /// Leaves a comment on the song at `at_ms`, or answers the comment `reply_to`, whose moment a
    /// reply takes. The answer stands in the sheet from then on: a comment first, a reply last in
    /// the thread its `parent` names. One comment is written at a time.
    pub async fn post(
        self: Arc<Self>,
        body: String,
        at_ms: u64,
        reply_to: Option<String>,
    ) -> Result<SongComment, CoreError> {
        self.run(|own| async move {
            let body = body.trim();
            ensure!(!body.is_empty(), "the comment says nothing");
            let _writing = own
                .writing
                .try_lock()
                .context("another comment is on its way")?;
            let answered = match reply_to {
                Some(id) => {
                    let held = own.held();
                    let answered = held.discussion.find(&id).cloned();
                    Some(answered.context("the comment to answer is gone")?)
                }
                None => None,
            };
            let signed = own.session().await?;
            let service: Arc<dyn CommentWriting> = signed
                .features
                .get()
                .context("the service takes no comments")?;
            let written = service
                .post_comment(
                    &own.id,
                    body,
                    Duration::from_millis(at_ms),
                    answered.as_ref(),
                )
                .await?;
            let mut held = own.held();
            let id = written.id.clone();
            held.discussion.place(written);
            held.changes += 1;
            own.found(&held, &id).context("the comment is gone")
        })
        .await
    }

    /// Deletes a comment the listener wrote, which leaves the sheet once the service took it off.
    pub async fn delete(self: Arc<Self>, comment_id: String) -> Result<(), CoreError> {
        self.run(|own| async move {
            let signed = own.session().await?;
            let service: Arc<dyn CommentWriting> = signed
                .features
                .get()
                .context("the service takes no comments")?;
            service.delete_comment(&own.id, &comment_id).await?;
            let mut held = own.held();
            held.discussion.remove(&comment_id);
            held.changes += 1;
            Ok(())
        })
        .await
    }

    /// Likes a comment or takes the like back, and answers the comment as it is then. The sheet has
    /// the change as soon as this starts, and has it no more when the service refuses.
    pub async fn set_liked(
        self: Arc<Self>,
        comment_id: String,
        liked: bool,
    ) -> Result<SongComment, CoreError> {
        self.run(|own| async move {
            let changed = own.held().like(&comment_id, liked);
            if changed {
                // Held until the answer is taken in, so two answers are in the order of their calls.
                let _liking = own.liking.lock().await;
                let written = async {
                    let signed = own.session().await?;
                    let service: Arc<dyn CommentLikes> = signed
                        .features
                        .get()
                        .context("the service takes no likes on comments")?;
                    service.set_comment_liked(&own.id, &comment_id, liked).await
                };
                let written = written.await;
                own.held()
                    .liked(&comment_id, written.is_ok().then_some(liked));
                written?;
            }
            let held = own.held();
            own.found(&held, &comment_id).context("the comment is gone")
        })
        .await
    }
}
