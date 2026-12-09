//! Reads an album, artist or playlist page while the pointer rests on a link to it, so a press
//! opens the page from what was already read.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{App, Context, Entity, Task};
use music::{ItemId, MediaKind};
use tokio::task::AbortHandle;

use crate::{Io, Library, Network, Session, SessionEvent, Shelf, Sonora};

/// How long the pointer rests on a link before its page is read. A pointer passing over a row of
/// cards on its way somewhere else stays on each for less.
const DWELL: Duration = Duration::from_millis(180);
/// How many pages are read ahead within [`WINDOW`], so sweeping the pointer over a page of links
/// spends a bounded share of the provider's request budget.
const BUDGET: usize = 30;
const WINDOW: Duration = Duration::from_secs(60);
/// The most rows a playlist may say it has and still be read ahead, since the whole of it is
/// read and some providers list it a hundred rows a request.
const ROWS: u32 = 500;

/// A page a link opens, as the pointer resting on the link names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Peek {
    Album(ItemId),
    Artist(ItemId),
    /// A playlist and how many rows it says it has, `0` when the link does not know.
    Playlist(ItemId, u32),
}

/// Reads ahead the page of the link the pointer rests on, one page at a time and only on a
/// provider that says the kind of page is cheap. Nothing it reads is shown or reported: the
/// catalog keeps it, and the page that opens next takes it from there.
pub struct Ahead {
    session: Entity<Session>,
    library: Entity<Library>,
    io: Io,
    /// The link the pointer rests on, while it waits out the dwell.
    resting: Option<(Peek, Task<()>)>,
    /// The read on its way, aborted when another one starts.
    reading: Option<(Peek, AbortHandle)>,
    /// When each read within the last [`WINDOW`] started, oldest first.
    spent: VecDeque<Instant>,
}

impl Peek {
    fn id(&self) -> &ItemId {
        match self {
            Peek::Album(id) | Peek::Artist(id) | Peek::Playlist(id, _) => id,
        }
    }

    fn kind(&self) -> MediaKind {
        match self {
            Peek::Album(_) => MediaKind::Album,
            Peek::Artist(_) => MediaKind::Artist,
            Peek::Playlist(..) => MediaKind::Playlist,
        }
    }
}

impl Ahead {
    pub fn new(session: Entity<Session>, library: Entity<Library>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event: &SessionEvent, _| {
            if matches!(event, SessionEvent::SignedOut | SessionEvent::WentOffline) {
                this.stop();
            }
        })
        .detach();
        Self {
            session,
            library,
            io: Io::global(cx),
            resting: None,
            reading: None,
            spent: VecDeque::new(),
        }
    }

    /// The app's one reader ahead.
    pub fn global(cx: &App) -> Entity<Self> {
        Sonora::global(cx).ahead.clone()
    }

    /// Tells it the pointer came to `peek`'s link, or left it when `resting` is false. The page
    /// is read once the pointer stayed for [`DWELL`].
    pub fn rest(&mut self, peek: Peek, resting: bool, cx: &mut Context<Self>) {
        if !resting {
            if self.resting.as_ref().is_some_and(|(at, _)| *at == peek) {
                self.resting = None;
            }
            return;
        }
        let waiting = self.resting.as_ref().map(|(at, _)| at);
        let read = self.reading.as_ref().map(|(at, _)| at);
        if waiting == Some(&peek) || read == Some(&peek) {
            return;
        }
        let dwelt = cx.spawn({
            let peek = peek.clone();
            async move |this, cx| {
                cx.background_executor().timer(DWELL).await;
                this.update(cx, |this, cx| {
                    this.resting = None;
                    this.read(peek, cx);
                })
                .ok();
            }
        });
        self.resting = Some((peek, dwelt));
    }

    /// Reads `peek`'s page unless it is already in the catalog, the provider turns its kind
    /// down, or the budget for the window is spent.
    fn read(&mut self, peek: Peek, cx: &mut Context<Self>) {
        let id = peek.id().clone();
        if id.is_local() || Network::lost(cx) {
            return;
        }
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            return;
        };
        let skip = match &peek {
            _ if !catalog.reads_ahead(peek.kind()) => Some("the provider reads none ahead"),
            Peek::Album(id) if catalog.peek_album(id.as_str()).is_some() => Some("cached"),
            Peek::Artist(id) if catalog.peek_artist(id.as_str()).is_some() => Some("cached"),
            Peek::Playlist(_, rows) if *rows > ROWS => Some("too many rows"),
            Peek::Playlist(id, _) if catalog.reading_ahead(id) => Some("already read"),
            _ => None,
        };
        if let Some(reason) = skip {
            log::debug!("ahead: skip {peek:?}, {reason}");
            return;
        }
        if !self.afford() {
            return;
        }
        let row = match &peek {
            Peek::Playlist(id, _) => self.library.read(cx).playlist(id).cloned(),
            Peek::Album(_) | Peek::Artist(_) => None,
        };

        if let Some((_, previous)) = self.reading.take() {
            previous.abort();
        }
        let started = Instant::now();
        let read = self.io.spawn({
            let peek = peek.clone();
            async move {
                let read = match &peek {
                    Peek::Album(id) => catalog.album(id.as_str()).await.map(|_| true),
                    Peek::Artist(id) => catalog.artist(id.as_str()).await.map(|_| true),
                    Peek::Playlist(id, _) => match row {
                        // The kept page opens at once and is read again then anyway.
                        Some(row) if catalog.kept_matches(&row).await => Ok(false),
                        _ => catalog.read_playlist_ahead(id).await.map(|()| true),
                    },
                };
                match read {
                    Ok(true) => log::debug!(
                        "ahead: read {peek:?} in {} ms",
                        started.elapsed().as_millis()
                    ),
                    Ok(false) => log::debug!("ahead: {peek:?} is kept and current"),
                    Err(error) => log::debug!("ahead: cannot read {peek:?}: {error:#}"),
                }
            }
        });
        self.reading = Some((peek, read.abort_handle()));
    }

    /// Counts one more read against [`BUDGET`], or says no when the window has spent it.
    fn afford(&mut self) -> bool {
        let now = Instant::now();
        while self
            .spent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= WINDOW)
        {
            self.spent.pop_front();
        }
        if self.spent.len() >= BUDGET {
            log::debug!("ahead: budget spent, reading nothing ahead for now");
            return false;
        }
        self.spent.push_back(now);
        true
    }

    /// Drops the wait and the read on its way, once there is no account left to read for.
    fn stop(&mut self) {
        self.resting = None;
        if let Some((_, read)) = self.reading.take() {
            read.abort();
        }
    }
}
