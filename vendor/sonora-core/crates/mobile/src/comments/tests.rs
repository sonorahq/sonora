//! The comments of a song against a made up service.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use music::features::Reposts as _;
use music::{Contributor, Features, Page, Shape, Track, TrackId, features};

use super::*;
use crate::player::tests::{FakeFactory, NoCatalogue};
use crate::reposts::Reposts;
use crate::session::Account;

const SLUG: &str = "made-up";

fn comment(id: &str) -> Comment {
    Comment {
        id: id.into(),
        author: Contributor {
            id: "ada".into(),
            name: "Ada".into(),
            avatar: None,
        },
        body: id.into(),
        mention: Some("@ada".into()),
        ..Comment::default()
    }
}

fn reply(id: &str, parent: &str) -> Comment {
    Comment {
        parent: Some(parent.into()),
        body: format!("@ada {id}"),
        ..comment(id)
    }
}

/// A service whose comments a test puts in: one listing per read, where a missing page is one
/// that breaks.
#[derive(Default)]
struct Talkative {
    listings: Mutex<VecDeque<Vec<Option<Vec<Comment>>>>>,
    answers: Mutex<Vec<Vec<Comment>>>,
    refuses: AtomicBool,
    reads: AtomicUsize,
    writes: Mutex<Vec<String>>,
    /// Holds the next listing back until it is let go.
    gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl Talkative {
    fn write(&self, what: String) -> Result<()> {
        self.writes.lock().unwrap().push(what);
        match self.refuses.load(Ordering::Relaxed) {
            true => Err(anyhow::anyhow!("refused")),
            false => Ok(()),
        }
    }
}

fn pages(listing: Vec<Option<Vec<Comment>>>) -> Pages<Comment> {
    let (sender, pages) = tokio::sync::mpsc::channel(8);
    for page in listing {
        let page = page.map(|items| Page { total: None, items });
        let page = page.ok_or_else(|| anyhow::anyhow!("the page broke"));
        sender.try_send(page).ok();
    }
    pages
}

#[async_trait]
impl Comments for Talkative {
    async fn comments(&self, _: &Track) -> Result<Pages<Comment>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        tokio::task::yield_now().await;
        let listing = self.listings.lock().unwrap().pop_front();
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.await.ok();
        }
        Ok(pages(listing.context("nothing left to read")?))
    }
    async fn comment_replies(&self, _: &str, _: &str) -> Result<Pages<Comment>> {
        let answers = std::mem::take(&mut *self.answers.lock().unwrap());
        Ok(pages(answers.into_iter().map(Some).collect()))
    }
}

#[async_trait]
impl CommentLikes for Talkative {
    async fn set_comment_liked(&self, _: &str, comment: &str, liked: bool) -> Result<()> {
        tokio::task::yield_now().await;
        self.write(format!("like {comment} {liked}"))
    }
}

#[async_trait]
impl CommentWriting for Talkative {
    async fn post_comment(
        &self,
        _: &str,
        body: &str,
        at: Duration,
        reply_to: Option<&Comment>,
    ) -> Result<Comment> {
        self.write(format!("post {body}"))?;
        Ok(Comment {
            at: Some(at),
            parent: reply_to.map(|answered| answered.id.clone()),
            ..comment(body)
        })
    }
    async fn delete_comment(&self, _: &str, comment: &str) -> Result<()> {
        self.write(format!("delete {comment}"))
    }
}

#[async_trait]
impl features::Reposts for Talkative {
    async fn reposted_tracks(&self) -> Result<Vec<String>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(vec!["old".into()])
    }
    async fn set_reposted(&self, id: &str, reposted: bool) -> Result<()> {
        self.write(format!("repost {id} {reposted}"))
    }
}

struct Rig {
    service: Arc<Talkative>,
    signed: Arc<Signed>,
    comments: Arc<SongComments>,
}

fn rig(listings: Vec<Vec<Option<Vec<Comment>>>>) -> Rig {
    let service = Arc::new(Talkative {
        listings: Mutex::new(listings.into()),
        ..Talkative::default()
    });
    let accounts = Arc::new(Accounts::of(Vec::new()));
    accounts.put(
        SLUG,
        Signed {
            api: Arc::new(NoCatalogue::default()),
            playback: Arc::new(FakeFactory(Default::default())),
            shape: Shape::Saved,
            features: Features::default()
                .with::<dyn Comments>(service.clone())
                .with::<dyn CommentLikes>(service.clone())
                .with::<dyn CommentWriting>(service.clone())
                .with::<dyn features::Reposts>(service.clone()),
            account: Account {
                slug: SLUG.into(),
                kind: SLUG.into(),
                service: SLUG.into(),
                name: "Ada".into(),
                avatar: None,
                profile: Some("ada".into()),
                page: None,
                authenticated: true,
                away: false,
                opening: false,
                catalog: false,
                downloads: false,
            },
            person: "Ada".into(),
        },
    );
    accounts.remember(
        SLUG,
        vec![Track {
            id: Some(TrackId::from("song")),
            ..Track::default()
        }],
    );
    let signed = accounts.signed(SLUG).unwrap();
    let comments = SongComments::new(&Handle::current(), &accounts, SLUG, &signed, "song");
    Rig {
        service,
        signed,
        comments: Arc::new(comments),
    }
}

fn shown(sheet: &CommentSheet) -> Vec<&str> {
    sheet
        .threads
        .iter()
        .map(|thread| thread.comment.id.as_str())
        .collect()
}

#[tokio::test]
async fn a_page_of_replies_reads_on_and_a_broken_page_keeps_the_rest() {
    let rig = rig(vec![
        vec![None],
        vec![
            Some(vec![comment("a"), reply("to a", "a")]),
            Some(vec![reply("more to a", "a")]),
            Some(vec![comment("b"), comment("c")]),
            None,
        ],
    ]);
    let comments = rig.comments;
    assert!(comments.clone().more().await.is_err());
    assert!(!comments.sheet().read && comments.sheet().more);

    // both ask at once and share one read
    let (first, second) = futures::join!(comments.clone().more(), comments.clone().more());
    let (sheet, second) = (first.unwrap(), second.unwrap());
    assert_eq!(sheet, second);
    assert_eq!(shown(&sheet), ["a", "b", "c"]);
    assert_eq!(rig.service.reads.load(Ordering::Relaxed), 2);
    let replies = &sheet.threads[0].replies;
    assert_eq!(replies[1].body, "more to a");
    assert!(!sheet.threads[0].more_replies);

    let sheet = comments.more().await.unwrap();
    assert!(!sheet.more);
    assert_eq!(shown(&sheet), ["a", "b", "c"]);
}

#[tokio::test]
async fn replies_kept_apart_are_read_until_the_last() {
    let opened = Comment {
        thread: Some("thread".into()),
        reply_count: 3,
        ..comment("a")
    };
    let rig = rig(vec![vec![Some(vec![opened])]]);
    *rig.service.answers.lock().unwrap() = vec![vec![comment("one")], vec![], vec![comment("two")]];
    let comments = rig.comments;
    let sheet = comments.clone().more().await.unwrap();
    assert!(sheet.threads[0].more_replies);
    for read in 1..=2 {
        let thread = comments.clone().more_replies("a".into()).await.unwrap();
        assert_eq!((thread.replies.len(), thread.more_replies), (read, true));
    }
    // a reply of the listener's own does not stand in for the one still to be read
    comments
        .clone()
        .post("mine".into(), 0, Some("a".into()))
        .await
        .unwrap();
    let thread = comments.sheet().threads.remove(0);
    assert_eq!((thread.reply_count, thread.more_replies), (4, true));
    // the service counted one it does not hand out
    let thread = comments.more_replies("a".into()).await.unwrap();
    assert_eq!((thread.reply_count, thread.more_replies), (4, false));
}

#[tokio::test]
async fn a_reload_that_fails_leaves_what_is_shown() {
    let rig = rig(vec![
        vec![Some(vec![comment("old")])],
        vec![None],
        vec![Some(vec![comment("new")]), Some(vec![comment("older")])],
    ]);
    let comments = rig.comments;
    comments.clone().more().await.unwrap();
    assert!(comments.clone().reload().await.is_err());
    assert_eq!(shown(&comments.sheet()), ["old"]);
    let sheet = comments.reload().await.unwrap();
    assert_eq!(shown(&sheet), ["new", "older"]);
}

#[tokio::test]
async fn a_reload_keeps_what_was_written_while_it_read() {
    let rig = rig(vec![
        vec![Some(vec![comment("a")])],
        vec![Some(vec![comment("a")])],
        vec![Some(vec![comment("mine"), comment("a")])],
    ]);
    let comments = rig.comments;
    comments.clone().more().await.unwrap();
    let (open, gate) = tokio::sync::oneshot::channel();
    *rig.service.gate.lock().unwrap() = Some(gate);
    let reload = tokio::spawn(comments.clone().reload());
    while rig.service.gate.lock().unwrap().is_some() {
        tokio::task::yield_now().await;
    }
    comments.post("mine".into(), 0, None).await.unwrap();
    open.send(()).unwrap();
    assert_eq!(shown(&reload.await.unwrap().unwrap()), ["mine", "a"]);
}

#[tokio::test]
async fn a_reload_keeps_a_like_the_service_took_while_it_read() {
    let liked = Comment {
        liked: true,
        likes: Some(1),
        ..comment("a")
    };
    let rig = rig(vec![
        vec![Some(vec![comment("a")])],
        vec![Some(vec![comment("a")])],
        vec![Some(vec![liked])],
    ]);
    let comments = rig.comments;
    comments.clone().more().await.unwrap();
    let (open, gate) = tokio::sync::oneshot::channel();
    *rig.service.gate.lock().unwrap() = Some(gate);
    let reload = tokio::spawn(comments.clone().reload());
    while rig.service.gate.lock().unwrap().is_some() {
        tokio::task::yield_now().await;
    }
    comments.set_liked("a".into(), true).await.unwrap();
    open.send(()).unwrap();
    assert!(reload.await.unwrap().unwrap().threads[0].comment.liked);
}

#[tokio::test]
async fn likes_refused_one_after_the_other_end_where_they_began() {
    let rig = rig(vec![vec![Some(vec![comment("a")])]]);
    let comments = rig.comments;
    comments.clone().more().await.unwrap();
    rig.service.refuses.store(true, Ordering::Relaxed);
    let (liked, taken_back) = futures::join!(
        comments.clone().set_liked("a".into(), true),
        comments.clone().set_liked("a".into(), false)
    );
    assert!(liked.is_err() && taken_back.is_err());
    assert!(!comments.sheet().threads[0].comment.liked);
}

#[tokio::test]
async fn what_the_listener_does_shows_and_a_refusal_is_undone() {
    let rig = rig(vec![vec![Some(vec![comment("a")])]]);
    let comments = rig.comments;
    comments.clone().more().await.unwrap();
    let written = comments
        .clone()
        .post(" hello ".into(), 1_500, Some("a".into()))
        .await
        .unwrap();
    assert_eq!(written.parent.as_deref(), Some("a"));
    assert!(written.mine);
    assert!(
        comments
            .clone()
            .set_liked("a".into(), true)
            .await
            .unwrap()
            .liked
    );

    rig.service.refuses.store(true, Ordering::Relaxed);
    assert!(comments.clone().set_liked("a".into(), false).await.is_err());
    assert!(comments.clone().delete("hello".into()).await.is_err());
    let thread = comments.sheet().threads.remove(0);
    assert_eq!(
        (thread.comment.liked, thread.comment.likes),
        (true, Some(1))
    );
    assert_eq!(thread.replies.len(), 1);

    rig.service.refuses.store(false, Ordering::Relaxed);
    comments.clone().delete("hello".into()).await.unwrap();
    assert!(comments.sheet().threads[0].replies.is_empty());
    assert!(comments.post("  ".into(), 0, None).await.is_err());
    assert_eq!(
        *rig.service.writes.lock().unwrap(),
        [
            "post hello",
            "like a true",
            "like a false",
            "delete hello",
            "delete hello"
        ]
    );
}

#[tokio::test]
async fn a_repost_made_here_counts_before_and_after_the_list_is_read() {
    let Rig {
        service, signed, ..
    } = rig(Vec::new());
    let reposts = Reposts::default();
    reposts
        .set(SLUG, &signed, &*service, "new", true)
        .await
        .unwrap();
    assert_eq!(reposts.known(SLUG, &signed, "new"), Some(true));
    assert_eq!(reposts.known(SLUG, &signed, "old"), None);
    assert!(reposts.read(SLUG, &signed, "old").await.unwrap());
    // the answer did not have it yet
    assert_eq!(reposts.known(SLUG, &signed, "new"), Some(true));
    reposts
        .set(SLUG, &signed, &*service, "old", false)
        .await
        .unwrap();
    assert!(!reposts.read(SLUG, &signed, "old").await.unwrap());
    assert_eq!(service.reads.load(Ordering::Relaxed), 1);
    assert_eq!(service.reposted_tracks().await.unwrap(), ["old"]);
}
