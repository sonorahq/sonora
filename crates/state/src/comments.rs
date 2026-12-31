//! The comments on the song playing, for the Comments panel of the right sidebar, or on a song
//! whose page asked for them. They load only while the panel is open, a page at a time, and the
//! ones left at a moment of the song are kept in the song's order as well, for the panel to pop
//! up as playback passes them. Replies sit in threads under the comment they answer, and the
//! listener can like comments and write their own where the provider lets them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use music::features::{self, CommentLikes, CommentWriting};
use music::{Comment, Contributor, Feature, MusicApi, Pages, TrackId};

use crate::tally::Tally;
use crate::{
    Io, Outcome, Playback, PlaybackState, Reposts, Session, SessionEvent, Sonora, Toasts, join,
};

/// What the panel has to show for the song playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommentsState {
    /// Nothing asked yet, or nothing playing.
    Idle,
    /// The song's provider keeps no comments.
    Unsupported,
    Loading,
    Ready,
    Failed(String),
}

/// The replies under one comment.
#[derive(Default)]
struct Thread {
    /// The replies read so far, oldest first.
    replies: Vec<Comment>,
    open: bool,
    /// Whether the provider that reads replies apart was asked for these yet.
    asked: bool,
    /// The rest of the replies read apart, when there are more. It is taken while a page is read.
    pages: Option<Pages<Comment>>,
    reading: bool,
    task: Option<Task<()>>,
}

pub struct Comments {
    playback: Entity<Playback>,
    session: Entity<Session>,
    io: Io,
    /// Whether the panel is open. Comments load only while it is.
    wanted: bool,
    /// A song the listener asked for the comments of from its page while another plays. Its
    /// comments show in place of the playing song's until the panel closes or it comes to play.
    chosen: Option<music::Track>,
    /// The song the comments belong to.
    track: Option<TrackId>,
    state: CommentsState,
    /// Every comment read so far that answers none, in the order the provider ranks them.
    comments: Vec<Comment>,
    /// The replies, by the comment they answer.
    threads: HashMap<String, Thread>,
    /// The ones left at a moment of the song, in the song's order.
    timed: Vec<Comment>,
    /// The rest of the listing, when it has more pages. It is taken while a page is read.
    pages: Option<Pages<Comment>>,
    /// Whether a page beyond the first is being read.
    reading: bool,
    task: Option<Task<()>>,
    /// Whether a comment the listener wrote is on its way, and why the last one failed.
    posting: bool,
    refused: Option<String>,
    /// How many comments the listener has written, so the field that wrote one can empty.
    posted: usize,
    /// Likes and comments on their way to the provider.
    writes: Vec<Task<()>>,
    /// How listeners took to the song, once its provider answered.
    engagement: Option<Tally>,
    counting: Option<Task<()>>,
    /// The people the listener follows who liked the song.
    likers: Vec<Contributor>,
    liking: Option<Task<()>>,
    /// The comments the provider's own player pins along the song, in the song's order, where
    /// it keeps them apart from the listing. They stand in for the timed comments read so far.
    pinned: Option<Vec<Comment>>,
    pinning: Option<Task<()>>,
}

impl Comments {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        reposts: Entity<Reposts>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        // counts that landed before every repost was read learn the listener's own once it is
        cx.observe(&reposts, |this, reposts, cx| {
            let reposts = reposts.read(cx);
            let Some(track) = this.track.clone() else {
                return;
            };
            if let Some(tally) = this.engagement.as_mut()
                && tally.learn_reposts(&track, reposts)
            {
                cx.notify();
            }
        })
        .detach();
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn | SessionEvent::SignedOut => {
                this.forget();
                this.chosen = None;
                this.follow(cx);
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();
        Self {
            playback,
            session,
            io,
            wanted: false,
            chosen: None,
            track: None,
            state: CommentsState::Idle,
            comments: Vec::new(),
            threads: HashMap::new(),
            timed: Vec::new(),
            pages: None,
            reading: false,
            task: None,
            posting: false,
            refused: None,
            posted: 0,
            writes: Vec::new(),
            engagement: None,
            counting: None,
            likers: Vec::new(),
            liking: None,
            pinned: None,
            pinning: None,
        }
    }

    /// How many listeners liked the song, the listener's own like taken in as it stands now.
    pub fn likes(&self, cx: &App) -> Option<u64> {
        self.engagement.as_ref()?.likes(self.track.as_ref()?, cx)
    }

    /// How many listeners reposted the song, the listener's own repost taken in as it stands
    /// now.
    pub fn reposts(&self, cx: &App) -> Option<u64> {
        self.engagement.as_ref()?.reposts(self.track.as_ref()?, cx)
    }

    /// The people the listener follows who liked the song. Empty where the provider cannot tell
    /// or none of them did.
    pub fn likers(&self) -> &[Contributor] {
        &self.likers
    }

    /// How many comments the song has, replies included.
    pub fn comment_count(&self) -> Option<u64> {
        self.engagement.as_ref()?.comments()
    }

    /// Whether the listener reposted the song.
    pub fn reposted(&self, cx: &App) -> bool {
        self.track
            .as_ref()
            .is_some_and(|track| Sonora::global(cx).reposts.read(cx).reposted(track))
    }

    /// Whether the listener can repost the song playing.
    pub fn can_repost(&self, cx: &App) -> bool {
        self.feature::<dyn features::Reposts>(cx).is_some()
    }

    /// Reposts the song to the listener's followers, or takes the repost back.
    pub fn repost(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.track.clone() else {
            return;
        };
        let reposts = Sonora::global(cx).reposts.clone();
        reposts.update(cx, |reposts, cx| reposts.toggle(&track, cx));
    }

    pub fn state(&self) -> &CommentsState {
        &self.state
    }

    /// The song the comments belong to.
    pub fn track(&self) -> Option<&TrackId> {
        self.track.as_ref()
    }

    /// Whether the panel is open and so wants the comments.
    pub fn wanted(&self) -> bool {
        self.wanted
    }

    /// Whether the comments are of the song playing, so a comment's moment plays it from there
    /// and one written lands at the moment playing. A song's page asks for those of another.
    pub fn of_playing(&self) -> bool {
        self.chosen.is_none()
    }

    /// Whether the open panel shows a song that plays right now, so the moment to show in it
    /// moves on its own.
    pub fn follows_playback(&self, cx: &App) -> bool {
        self.wanted
            && self.of_playing()
            && *self.playback.read(cx).state() == PlaybackState::Playing
    }

    /// The song the comments belong to, as the page that asked for them or the queue lists it.
    pub fn song(&self, cx: &App) -> Option<music::Track> {
        let track = self.track.as_ref()?;
        self.chosen
            .clone()
            .or_else(|| self.playback.read(cx).shown_track(cx))
            .filter(|song| song.id.as_ref() == Some(track))
    }

    /// Shows the comments of `song` in place of the playing song's, as its page asks. The panel
    /// goes back to the song playing once it closes.
    pub fn choose(&mut self, song: music::Track, cx: &mut Context<Self>) {
        if song.id.is_none() {
            return;
        }
        self.chosen = Some(song);
        self.follow(cx);
    }

    /// Every comment read so far that answers none, in the order the provider ranks them.
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// The replies to `comment` read so far, oldest first.
    pub fn replies(&self, comment: &str) -> &[Comment] {
        self.threads
            .get(comment)
            .map_or(&[], |thread| thread.replies.as_slice())
    }

    /// How many replies `comment` has, as far as anyone can tell yet.
    pub fn reply_count(&self, comment: &Comment) -> usize {
        comment.reply_count.max(self.replies(&comment.id).len())
    }

    /// Whether the replies to `comment` show.
    pub fn thread_open(&self, comment: &str) -> bool {
        self.threads.get(comment).is_some_and(|thread| thread.open)
    }

    /// Whether replies to `comment` are on their way.
    pub fn thread_reading(&self, comment: &str) -> bool {
        self.threads
            .get(comment)
            .is_some_and(|thread| thread.reading)
    }

    /// Whether `comment` has replies its provider has not answered yet.
    pub fn thread_has_more(&self, comment: &Comment) -> bool {
        self.threads.get(&comment.id).is_some_and(|thread| {
            thread.pages.is_some() && thread.replies.len() < comment.reply_count
        })
    }

    /// Whether the listener can like comments on the song playing.
    pub fn can_like(&self, cx: &App) -> bool {
        self.feature::<dyn CommentLikes>(cx).is_some()
    }

    /// Whether the listener can write comments on the song playing: where the provider lets
    /// them, unless whoever uploaded it turned its comments off.
    pub fn can_write(&self, cx: &App) -> bool {
        self.feature::<dyn CommentWriting>(cx).is_some() && !self.closed()
    }

    /// Whether the listener wrote `comment`, which they can delete where they can write.
    pub fn wrote(&self, comment: &Comment, cx: &App) -> bool {
        self.can_write(cx)
            && self
                .session
                .read(cx)
                .own_page()
                .is_some_and(|me| me == comment.author.id)
    }

    /// Deletes a comment the listener wrote, taking it off the song once the provider has.
    pub fn delete(&mut self, comment: &str, cx: &mut Context<Self>) {
        let Some((track, client)) = self.target::<dyn CommentWriting>(cx) else {
            return;
        };
        let id = comment.to_owned();
        let asked = id.clone();
        let write = self
            .io
            .spawn(async move { client.delete_comment(&track, &asked).await });
        let held = self.track.clone();
        self.writes.retain(|task| !task.is_ready());
        self.writes.push(cx.spawn(async move |this, cx| {
            let done = join(write).await;
            this.update(cx, |this, cx| {
                match crate::settled(done, cx) {
                    Ok(()) if this.track == held => this.remove(&id),
                    Ok(()) => {}
                    Err(reason) => {
                        log::warn!("comments: cannot delete a comment: {reason}");
                        Toasts::show(Outcome::Failed, "toast-comment-delete-failed", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Takes the comment `id` off the song: off the list or its thread, and off the moments
    /// it pops up at, one fewer counted.
    fn remove(&mut self, id: &str) {
        // one the song does not hold, as after a change of song, leaves it as it is
        let Some(found) = self.find(id) else {
            return;
        };
        let parent = found.parent.clone();
        self.comments.retain(|comment| comment.id != id);
        self.threads.remove(id);
        self.timed.retain(|comment| comment.id != id);
        if let Some(pinned) = self.pinned.as_mut() {
            pinned.retain(|comment| comment.id != id);
        }
        for thread in self.threads.values_mut() {
            thread.replies.retain(|comment| comment.id != id);
        }
        // the thread it answered counts one reply fewer
        if let Some(parent) = parent.and_then(|parent| self.find(&parent)) {
            parent.reply_count = parent.reply_count.saturating_sub(1);
        }
        if let Some(counted) = self.engagement.as_mut() {
            let comments = &mut counted.engagement.comments;
            *comments = comments.map(|count| count.saturating_sub(1));
        }
    }

    /// Whether the song holds the comment `id`, among the comments or the replies.
    pub fn holds(&self, id: &str) -> bool {
        self.comments.iter().any(|comment| comment.id == id)
            || self
                .threads
                .values()
                .any(|thread| thread.replies.iter().any(|comment| comment.id == id))
    }

    /// Whether whoever uploaded the song turned its comments off.
    pub fn closed(&self) -> bool {
        self.engagement
            .as_ref()
            .is_some_and(|counted| counted.engagement.closed)
    }

    /// Whether a comment the listener wrote is on its way.
    pub fn posting(&self) -> bool {
        self.posting
    }

    /// Why the comment the listener wrote last did not go through.
    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    /// How many comments the listener has written while the app runs.
    pub fn posted(&self) -> usize {
        self.posted
    }

    /// The comments left at a moment of the song, in the song's order: the ones the provider
    /// pins along the song where it keeps them apart, else the timed ones read so far.
    pub fn timed(&self) -> &[Comment] {
        self.pinned.as_deref().unwrap_or(&self.timed)
    }

    /// Whether the listing has pages not read yet.
    pub fn has_more(&self) -> bool {
        self.pages.is_some() || self.reading
    }

    /// Whether the song playing, or the one chosen from its page while the panel is open, can
    /// carry comments, which is what puts the panel's button in the bars.
    pub fn available(&self, cx: &App) -> bool {
        let playing = self.playback.read(cx).shown_track(cx);
        [self.chosen.as_ref(), playing.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|song| song.id.as_ref())
            .any(|id| self.supports(id, cx))
    }

    /// Opens or closes the panel's interest. Opening loads the song's comments when they are not
    /// in yet.
    pub fn want(&mut self, wanted: bool, cx: &mut Context<Self>) {
        if self.wanted == wanted {
            return;
        }
        self.wanted = wanted;
        // a song chosen from its page is let go with the panel
        if !wanted {
            self.chosen = None;
        }
        self.follow(cx);
        // the panel's timers run only while it is wanted, and they start and stop on this notify
        cx.notify();
    }

    /// Reads the next page of the listing, unless one is on its way or none is left.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        if self.reading || self.state != CommentsState::Ready {
            return;
        }
        let Some(mut pages) = self.pages.take() else {
            return;
        };
        self.reading = true;
        let track = self.track.clone();
        let read = self.io.spawn(async move {
            let page = pages.recv().await;
            (pages, page)
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                if this.track != track {
                    return;
                }
                this.reading = false;
                match read {
                    Ok((pages, Some(Ok(page)))) => {
                        this.take(page.items);
                        this.pages = Some(pages);
                    }
                    // the listing broke on a page; what was read stays up
                    Ok((_, Some(Err(error)))) => {
                        log::warn!("comments: cannot read more: {error:#}")
                    }
                    Ok((_, None)) => {}
                    Err(error) => log::warn!("comments: the read stopped: {error}"),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Shows or hides the replies to `comment`. Showing them the first time asks a provider
    /// that reads replies apart for them.
    pub fn toggle_thread(&mut self, comment: &Comment, cx: &mut Context<Self>) {
        let thread = self.threads.entry(comment.id.clone()).or_default();
        thread.open = !thread.open;
        let first = thread.open && !thread.asked;
        if let (true, Some(from)) = (first, comment.thread.clone()) {
            thread.asked = true;
            self.read_replies(comment.id.clone(), Some(from), cx);
        }
        cx.notify();
    }

    /// Reads the next page of the replies to `comment`.
    pub fn more_replies(&mut self, comment: &str, cx: &mut Context<Self>) {
        if self.thread_reading(comment) {
            return;
        }
        self.read_replies(comment.to_owned(), None, cx);
    }

    /// Likes `comment`, or takes the like back, at once on screen and then with the provider,
    /// which puts it back as it was when it refuses.
    pub fn like(&mut self, comment: &str, cx: &mut Context<Self>) {
        let Some((track, client)) = self.target::<dyn CommentLikes>(cx) else {
            return;
        };
        let Some(held) = self.find(comment) else {
            return;
        };
        let liked = !held.liked;
        held.liked = liked;
        held.likes = Some(match liked {
            true => held.likes.unwrap_or(0) + 1,
            false => held.likes.unwrap_or(1).saturating_sub(1),
        });
        cx.notify();
        let id = comment.to_owned();
        let asked = id.clone();
        let write = self
            .io
            .spawn(async move { client.set_comment_liked(&track, &asked, liked).await });
        let held = self.track.clone();
        self.writes.retain(|task| !task.is_ready());
        self.writes.push(cx.spawn(async move |this, cx| {
            let done = join(write).await;
            this.update(cx, |this, cx| {
                let Err(error) = done else {
                    return;
                };
                log::warn!("comments: cannot change a like: {error:#}");
                if this.track != held {
                    return;
                }
                if let Some(comment) = this.find(&id) {
                    comment.liked = !liked;
                    comment.likes = comment.likes.map(|likes| match liked {
                        true => likes.saturating_sub(1),
                        false => likes + 1,
                    });
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Writes `body` on the song playing at the moment it is at, or as a reply to `reply_to`.
    pub fn post(&mut self, body: &str, reply_to: Option<&Comment>, cx: &mut Context<Self>) {
        let body = body.trim().to_owned();
        if body.is_empty() || self.posting {
            return;
        }
        let Some((track, client)) = self.target::<dyn CommentWriting>(cx) else {
            return;
        };
        // a comment on a song that does not play lands at its start
        let at = match self.chosen {
            Some(_) => Duration::ZERO,
            None => self.playback.read(cx).live_position(),
        };
        let parent = reply_to.cloned();
        self.posting = true;
        self.refused = None;
        cx.notify();
        let write = self.io.spawn(async move {
            client
                .post_comment(&track, &body, at, parent.as_ref())
                .await
        });
        let held = self.track.clone();
        self.writes.retain(|task| !task.is_ready());
        self.writes.push(cx.spawn(async move |this, cx| {
            let done = join(write).await;
            this.update(cx, |this, cx| {
                if this.track != held {
                    return;
                }
                this.posting = false;
                match crate::settled(done, cx) {
                    Ok(comment) => {
                        this.posted += 1;
                        this.place(comment);
                        if let Some(counted) = this.engagement.as_mut() {
                            let comments = &mut counted.engagement.comments;
                            *comments = comments.map(|count| count + 1);
                        }
                    }
                    Err(reason) => {
                        log::warn!("comments: cannot write a comment: {reason}");
                        this.refused = Some(reason);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Follows the song playing, or the one chosen from its page: a new one drops the comments
    /// of the last, and the panel being open loads the new one's.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let playing = self
            .playback
            .read(cx)
            .shown_track(cx)
            .and_then(|track| track.id)
            .filter(|id| !id.is_station());
        // a chosen song that comes to play is the song playing from then on
        if self.chosen.as_ref().is_some_and(|song| song.id == playing) {
            self.chosen = None;
            cx.notify();
        }
        let song = match &self.chosen {
            Some(song) => song.id.clone(),
            None => playing,
        };
        if song != self.track {
            self.forget();
            self.track = song;
            cx.notify();
        }
        if !self.wanted || self.state != CommentsState::Idle {
            return;
        }
        let Some(track) = self.track.clone() else {
            return;
        };
        self.load(track, cx);
    }

    /// Reads the first page of the song's comments.
    fn load(&mut self, track: TrackId, cx: &mut Context<Self>) {
        let shelf = Shelf::of_track(&track);
        let session = self.session.read(cx);
        let client = match self.supports(&track, cx) {
            true => session
                .client_of(shelf)
                .zip(session.features_of(shelf).get::<dyn features::Comments>()),
            false => None,
        };
        // the provider reads whose track it is off the track as it listed it
        let listed = self.song(cx);
        let (Some((client, comments)), Some(listed)) = (client, listed) else {
            self.state = CommentsState::Unsupported;
            cx.notify();
            return;
        };
        self.state = CommentsState::Loading;
        self.count(&track, client, cx);
        self.pin(&track, &listed, comments.clone(), cx);
        let read = self.io.spawn(async move {
            let mut pages = comments.comments(&listed).await?;
            let first = pages.recv().await.transpose()?;
            Ok((pages, first))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(read).await;
            this.update(cx, |this, cx| {
                if this.track.as_ref() != Some(&track) {
                    return;
                }
                match crate::settled(loaded, cx) {
                    Ok((pages, first)) => {
                        this.state = CommentsState::Ready;
                        if let Some(first) = first {
                            this.take(first.items);
                            this.pages = Some(pages);
                        }
                    }
                    Err(reason) => {
                        log::warn!("comments: cannot load: {reason}");
                        this.state = CommentsState::Failed(reason);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Reads the comments the provider pins along the song `track`, as `listed`, beside the
    /// listing, so they pop up as playback passes them however little of the listing is read.
    fn pin(
        &mut self,
        track: &TrackId,
        listed: &music::Track,
        comments: Arc<dyn features::Comments>,
        cx: &mut Context<Self>,
    ) {
        let listed = listed.clone();
        let read = self
            .io
            .spawn(async move { comments.timed_comments(&listed).await });
        let held = track.clone();
        self.pinning = Some(cx.spawn(async move |this, cx| {
            let pinned = join(read).await;
            this.update(cx, |this, cx| {
                if this.track.as_ref() != Some(&held) {
                    return;
                }
                match pinned {
                    Ok(Some(mut pinned)) => {
                        pinned.sort_by_key(|comment| comment.at.unwrap_or_default());
                        this.pinned = Some(pinned);
                    }
                    Ok(None) => {}
                    // the timed comments of the listing stand in
                    Err(error) => {
                        log::warn!("comments: cannot read the pinned comments: {error:#}")
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads how listeners took to the song `track`, beside its comments.
    fn count(&mut self, track: &TrackId, client: Arc<dyn MusicApi>, cx: &mut Context<Self>) {
        let Some(id) = track.provider().map(str::to_owned) else {
            return;
        };
        self.read_likers(&id, track, client.clone(), cx);
        let read = self.io.spawn(async move { client.engagement(&id).await });
        let held = track.clone();
        self.counting = Some(cx.spawn(async move |this, cx| {
            let counted = join(read).await;
            this.update(cx, |this, cx| {
                if this.track.as_ref() != Some(&held) {
                    return;
                }
                match counted {
                    Ok(engagement) => this.engagement = Some(Tally::new(engagement, &held, cx)),
                    Err(error) => {
                        log::warn!("comments: cannot count the song's listeners: {error:#}")
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads who of the people the listener follows liked the song `track`, whose provider id is
    /// `id`.
    fn read_likers(
        &mut self,
        id: &str,
        track: &TrackId,
        client: Arc<dyn MusicApi>,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        let read = self
            .io
            .spawn(async move { client.followed_likers(&id).await });
        let held = track.clone();
        self.liking = Some(cx.spawn(async move |this, cx| {
            let likers = join(read).await;
            this.update(cx, |this, cx| {
                if this.track.as_ref() != Some(&held) {
                    return;
                }
                match likers {
                    Ok(likers) => this.likers = likers,
                    Err(error) => log::warn!("comments: cannot read who liked the song: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Adds a page to what was read: a reply to its thread, any other comment to the list, and
    /// the timed ones among those to the song's order as well.
    fn take(&mut self, page: Vec<Comment>) {
        for comment in page {
            match comment.parent.clone() {
                Some(parent) => self
                    .threads
                    .entry(parent)
                    .or_default()
                    .replies
                    .push(comment),
                None => {
                    if comment.at.is_some() {
                        self.timed.push(comment.clone());
                    }
                    self.comments.push(comment);
                }
            }
        }
        self.timed
            .sort_by_key(|comment| comment.at.unwrap_or(Duration::ZERO));
    }

    /// Puts a comment the listener wrote where it belongs: a reply at the end of its thread,
    /// which opens, any other comment first.
    fn place(&mut self, comment: Comment) {
        let Some(parent) = comment.parent.clone() else {
            if let Some(at) = comment.at {
                for timed in [Some(&mut self.timed), self.pinned.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    let spot = timed.partition_point(|held| held.at.unwrap_or_default() <= at);
                    timed.insert(spot, comment.clone());
                }
            }
            self.comments.insert(0, comment);
            return;
        };
        let thread = self.threads.entry(parent).or_default();
        thread.open = true;
        thread.replies.push(comment);
    }

    /// Reads a page of replies to `comment`: the first from `from`, or the next of those already
    /// asked for.
    fn read_replies(&mut self, comment: String, from: Option<String>, cx: &mut Context<Self>) {
        let Some((track, client)) = self.target::<dyn features::Comments>(cx) else {
            return;
        };
        let thread = self.threads.entry(comment.clone()).or_default();
        let pages = thread.pages.take();
        if from.is_none() && pages.is_none() {
            return;
        }
        thread.reading = true;
        let read = self.io.spawn(async move {
            let mut pages = match (pages, from) {
                (Some(pages), _) => pages,
                (None, Some(from)) => client.comment_replies(&track, &from).await?,
                (None, None) => anyhow::bail!("no replies to read"),
            };
            let page = pages.recv().await.transpose()?;
            Ok((pages, page))
        });
        let held = self.track.clone();
        thread.task = Some(cx.spawn(async move |this, cx| {
            let read = join(read).await;
            this.update(cx, |this, cx| {
                if this.track != held {
                    return;
                }
                let Some(thread) = this.threads.get_mut(&comment) else {
                    return;
                };
                thread.reading = false;
                match read {
                    Ok((pages, Some(page))) if !page.items.is_empty() => {
                        thread.replies.extend(page.items);
                        thread.pages = Some(pages);
                    }
                    // the replies ended
                    Ok(_) => {}
                    Err(error) => {
                        log::warn!("comments: cannot read replies: {error:#}");
                        // a thread that never opened asks again the next time it opens
                        if thread.replies.is_empty() {
                            thread.asked = false;
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The comment `id`, among the comments or the replies.
    fn find(&mut self, id: &str) -> Option<&mut Comment> {
        if let Some(comment) = self.comments.iter_mut().find(|comment| comment.id == id) {
            return Some(comment);
        }
        self.threads
            .values_mut()
            .flat_map(|thread| thread.replies.iter_mut())
            .find(|comment| comment.id == id)
    }

    /// The provider's id of the song playing and the feature `T` of its provider, where the
    /// provider has it.
    fn target<T: Feature + ?Sized>(&self, cx: &App) -> Option<(String, Arc<T>)> {
        let track = self.track.as_ref()?;
        let feature = self.feature::<T>(cx)?;
        Some((track.provider()?.to_owned(), feature))
    }

    /// The feature `T` of the provider of the song playing, where it has it.
    fn feature<T: Feature + ?Sized>(&self, cx: &App) -> Option<Arc<T>> {
        let track = self.track.as_ref()?;
        self.session
            .read(cx)
            .features_of(Shelf::of_track(track))
            .get::<T>()
    }

    /// Whether the song `track` can carry comments: its provider keeps them, and it is no
    /// local file or station.
    pub fn supports(&self, track: &TrackId, cx: &App) -> bool {
        !track.is_local()
            && !track.is_station()
            && self
                .session
                .read(cx)
                .features_of(Shelf::of_track(track))
                .has::<dyn features::Comments>()
    }

    fn forget(&mut self) {
        self.state = CommentsState::Idle;
        self.comments.clear();
        self.threads.clear();
        self.timed.clear();
        self.posting = false;
        self.refused = None;
        self.pages = None;
        self.reading = false;
        self.task = None;
        self.engagement = None;
        self.counting = None;
        self.likers.clear();
        self.liking = None;
        self.pinned = None;
        self.pinning = None;
    }
}
