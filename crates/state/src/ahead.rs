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

/// What the pointer rests on: a card, or a link in a line of text, which can sit inside a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Card,
    Link,
}

/// Reads ahead the page of the link the pointer rests on, one page at a time and only on a
/// provider that says the kind of page is cheap. Nothing it reads is shown or reported: the
/// catalog keeps it, and the page that opens next takes it from there.
pub struct Ahead {
    session: Entity<Session>,
    library: Entity<Library>,
    io: Io,
    /// The card the pointer is over.
    card: Option<Peek>,
    /// The link the pointer is over, which wins over the card it sits in.
    link: Option<Peek>,
    /// The page the pointer rests on, while it waits out the dwell.
    resting: Option<(Peek, Task<()>)>,
    /// The read on its way. It runs to its end, since a page that opened meanwhile waits on the
    /// same read in the catalog.
    reading: Option<Reading>,
    /// The page the pointer rested on while another was read, read as soon as that one ends.
    next: Option<Peek>,
    /// When each read within the last [`WINDOW`] started, oldest first.
    spent: VecDeque<Instant>,
}

/// A read ahead on its way: the page, the read itself and the task that hears it end.
struct Reading {
    peek: Peek,
    read: AbortHandle,
    _heard: Task<()>,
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
            card: None,
            link: None,
            resting: None,
            reading: None,
            next: None,
            spent: VecDeque::new(),
        }
    }

    /// The app's one reader ahead.
    pub fn global(cx: &App) -> Entity<Self> {
        Sonora::global(cx).ahead.clone()
    }

    /// Tells it the pointer came to a `spot` leading to `peek`'s page, or left it when `resting`
    /// is false. The page is read once the pointer stayed for [`DWELL`].
    pub fn rest(&mut self, peek: Peek, spot: Spot, resting: bool, cx: &mut Context<Self>) {
        let over = match spot {
            Spot::Card => &mut self.card,
            Spot::Link => &mut self.link,
        };
        match resting {
            true => *over = Some(peek),
            false if over.as_ref() == Some(&peek) => *over = None,
            false => {}
        }
        self.aim(cx);
    }

    /// Waits out the dwell on what the pointer is over, a link before the card around it, and
    /// drops the wait once the pointer is over nothing.
    fn aim(&mut self, cx: &mut Context<Self>) {
        let Some(peek) = self.link.clone().or_else(|| self.card.clone()) else {
            self.resting = None;
            return;
        };
        if self.resting.as_ref().is_some_and(|(at, _)| *at == peek) {
            return;
        }
        let read = self.reading.as_ref().map(|reading| &reading.peek);
        if read == Some(&peek) || self.next.as_ref() == Some(&peek) {
            self.resting = None;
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
    /// down, or the budget for the window is spent. While another read runs it waits as the next
    /// one, in place of any page that waited before it.
    fn read(&mut self, peek: Peek, cx: &mut Context<Self>) {
        let id = peek.id().clone();
        if id.is_local() || Network::lost(cx) {
            return;
        }
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            return;
        };
        let row = match &peek {
            Peek::Playlist(id, _) => self.library.read(cx).playlist(id).cloned(),
            Peek::Album(_) | Peek::Artist(_) => None,
        };
        let listed = row.as_ref().map_or(0, |row| row.track_count);
        let skip = match &peek {
            _ if !catalog.reads_ahead(peek.kind()) => Some("the provider reads none ahead"),
            Peek::Album(id) if catalog.peek_album(id.as_str()).is_some() => Some("cached"),
            Peek::Artist(id) if catalog.peek_artist(id.as_str()).is_some() => Some("cached"),
            Peek::Playlist(_, rows) if (*rows).max(listed) > ROWS => Some("too many rows"),
            Peek::Playlist(id, _) if catalog.reading_ahead(id) => Some("already read"),
            _ => None,
        };
        if let Some(reason) = skip {
            log::debug!("ahead: skip {peek:?}, {reason}");
            return;
        }
        if self.reading.is_some() {
            self.next = Some(peek);
            return;
        }
        if !self.afford() {
            return;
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
                    Ok(false) => {
                        log::debug!("ahead: {peek:?} is kept and current");
                        return false;
                    }
                    Err(error) => log::debug!("ahead: cannot read {peek:?}: {error:#}"),
                }
                true
            }
        });
        let abort = read.abort_handle();
        let heard = cx.spawn(async move |this, cx| {
            let asked = read.await.unwrap_or(true);
            this.update(cx, |this, cx| this.done(asked, cx)).ok();
        });
        self.reading = Some(Reading {
            peek,
            read: abort,
            _heard: heard,
        });
    }

    /// Takes the end of the read on its way. A read that asked the provider nothing gives its
    /// place in the budget back, and the page that waited is read next.
    fn done(&mut self, asked: bool, cx: &mut Context<Self>) {
        self.reading = None;
        if !asked {
            self.spent.pop_back();
        }
        if let Some(next) = self.next.take() {
            self.read(next, cx);
        }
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

    /// Drops the wait, the read on its way and the page that waited, once there is no account
    /// left to read for.
    fn stop(&mut self) {
        self.card = None;
        self.link = None;
        self.resting = None;
        self.next = None;
        if let Some(reading) = self.reading.take() {
            reading.read.abort();
        }
    }
}
