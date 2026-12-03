//! The comments on the song playing, for the Comments panel of the right sidebar. They load only
//! while the panel is open, a page at a time, and the ones left at a moment of the song are kept
//! in the song's order as well, for the panel to pop up as playback passes them.

use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use music::{Comment, Pages, TrackId};

use crate::library::Shelf;
use crate::{Io, Playback, Session, SessionEvent, join};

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

pub struct Comments {
    playback: Entity<Playback>,
    session: Entity<Session>,
    io: Io,
    /// Whether the panel is open. Comments load only while it is.
    wanted: bool,
    /// The song the comments belong to.
    track: Option<TrackId>,
    state: CommentsState,
    /// Every comment read so far, newest first.
    comments: Vec<Comment>,
    /// The ones left at a moment of the song, in the song's order.
    timed: Vec<Comment>,
    /// The rest of the listing, when it has more pages. It is taken while a page is read.
    pages: Option<Pages<Comment>>,
    /// Whether a page beyond the first is being read.
    reading: bool,
    task: Option<Task<()>>,
}

impl Comments {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn | SessionEvent::SignedOut => {
                this.forget();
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
            track: None,
            state: CommentsState::Idle,
            comments: Vec::new(),
            timed: Vec::new(),
            pages: None,
            reading: false,
            task: None,
        }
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

    /// Every comment read so far, newest first.
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// The comments left at a moment of the song, in the song's order.
    pub fn timed(&self) -> &[Comment] {
        &self.timed
    }

    /// Whether the listing has pages not read yet.
    pub fn has_more(&self) -> bool {
        self.pages.is_some() || self.reading
    }

    /// Whether the song playing can carry comments, which is what puts the panel's button in the
    /// player bar.
    pub fn available(&self, cx: &App) -> bool {
        self.playback
            .read(cx)
            .shown_track(cx)
            .and_then(|track| track.id)
            .is_some_and(|id| self.supports(&id, cx))
    }

    /// Opens or closes the panel's interest. Opening loads the song's comments when they are not
    /// in yet.
    pub fn want(&mut self, wanted: bool, cx: &mut Context<Self>) {
        if self.wanted == wanted {
            return;
        }
        self.wanted = wanted;
        self.follow(cx);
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

    /// Follows the song playing: a new one drops the comments of the last, and the panel being
    /// open loads the new one's.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let playing = self
            .playback
            .read(cx)
            .shown_track(cx)
            .and_then(|track| track.id)
            .filter(|id| !id.is_station());
        if playing != self.track {
            self.forget();
            self.track = playing;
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
        let client = match self.supports(&track, cx) {
            true => self.session.read(cx).client_of(Shelf::of_track(&track)),
            false => None,
        };
        let (Some(client), Some(id)) = (client, track.provider().map(str::to_owned)) else {
            self.state = CommentsState::Unsupported;
            cx.notify();
            return;
        };
        self.state = CommentsState::Loading;
        let read = self.io.spawn(async move {
            let mut pages = client.comments(&id).await?;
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

    /// Adds a page to what was read, keeping the timed ones in the song's order.
    fn take(&mut self, page: Vec<Comment>) {
        let timed = page.iter().filter(|comment| comment.at.is_some()).cloned();
        self.timed.extend(timed);
        self.timed
            .sort_by_key(|comment| comment.at.unwrap_or(Duration::ZERO));
        self.comments.extend(page);
    }

    fn supports(&self, track: &TrackId, cx: &App) -> bool {
        !track.is_local()
            && !track.is_station()
            && self
                .session
                .read(cx)
                .capabilities_of(Shelf::of_track(track))
                .comments
    }

    fn forget(&mut self) {
        self.state = CommentsState::Idle;
        self.comments.clear();
        self.timed.clear();
        self.pages = None;
        self.reading = false;
        self.task = None;
    }
}
