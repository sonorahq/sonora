//! The songs friends play, on the provider the listener is signed in to. They are looked up while the
//! Friends panel shows them, so a press opens the album at once.

use std::collections::{HashMap, HashSet, VecDeque};

use gpui::{App, Context, Entity, EventEmitter, Task};
use logic::links::song_on;
use logic::pages::Peek;
use music::{ItemId, SongRef, Track};

use crate::{Ahead, Io, Outcome, Session, SessionEvent, Shelf, Spot, Toasts};

/// How many answers are kept before the ones of songs nobody plays any more go.
const KEPT: usize = 256;

/// A song the listener pressed, found on their provider, for the app to open the page of.
pub struct SongFound(pub Track);

/// Finds songs on the listener's provider, one at a time and the one under the pointer first.
pub struct SongFinder {
    session: Entity<Session>,
    io: Io,
    /// The songs on show, which are looked up in this order.
    shown: Vec<SongRef>,
    /// What came of the lookups that got an answer, with `None` for a song the provider lacks.
    answers: HashMap<SongRef, Option<Track>>,
    /// The songs whose lookup broke off, which are tried again once other songs show.
    broken: HashSet<SongRef>,
    /// The songs to look up before the ones on show.
    urgent: VecDeque<SongRef>,
    finding: Option<(SongRef, Task<()>)>,
    /// The song under the pointer.
    resting: Option<SongRef>,
    /// The song whose page opens as soon as it is found.
    pressed: Option<SongRef>,
    /// The song the album page has yet to point out.
    sought: Option<Track>,
}

impl EventEmitter<SongFound> for SongFinder {}

impl SongFinder {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event: &SessionEvent, cx| {
            if let SessionEvent::SignedIn | SessionEvent::SignedOut | SessionEvent::WentOffline =
                event
            {
                this.forget(cx);
            }
        })
        .detach();
        Self {
            session,
            io,
            shown: Vec::new(),
            answers: HashMap::new(),
            broken: HashSet::new(),
            urgent: VecDeque::new(),
            finding: None,
            resting: None,
            pressed: None,
            sought: None,
        }
    }

    /// Looks up `songs`, the ones on show now. An empty list ends the lookups.
    pub fn follow(&mut self, songs: Vec<SongRef>, cx: &mut Context<Self>) {
        if songs != self.shown {
            self.broken.clear();
        }
        self.shown = songs;
        // a link that is no longer drawn never tells that the pointer left it
        if let Some(gone) = self.resting.take_if(|song| !self.shown.contains(song)) {
            self.read_ahead(&gone, false, cx);
        }
        if self.answers.len() > KEPT {
            let shown = &self.shown;
            self.answers.retain(|song, _| shown.contains(song));
        }
        self.advance(cx);
    }

    /// Whether a press on `song` can lead anywhere: a provider is signed in, and it is not known to
    /// lack the song.
    pub fn leads(&self, song: &SongRef, cx: &App) -> bool {
        self.session.read(cx).client().is_some() && !matches!(self.answers.get(song), Some(None))
    }

    /// Tells it the pointer came to `song` or left it. The album of the song is read ahead while the
    /// pointer rests there.
    pub fn rest(&mut self, song: &SongRef, resting: bool, cx: &mut Context<Self>) {
        match resting {
            true => {
                self.resting = Some(song.clone());
                self.hurry(song, cx);
            }
            false if self.resting.as_ref() == Some(song) => self.resting = None,
            false => {}
        }
        self.read_ahead(song, resting, cx);
    }

    /// Opens the album of `song`, right away when it was found already and once it is otherwise.
    pub fn open(&mut self, song: &SongRef, cx: &mut Context<Self>) {
        match self.answers.get(song).cloned() {
            Some(found) => self.arrive(song, found, cx),
            None => {
                self.pressed = Some(song.clone());
                self.broken.remove(song);
                self.hurry(song, cx);
            }
        }
    }

    /// Drops a press whose song was not found yet, since the listener went somewhere else.
    pub fn let_go(&mut self) {
        self.pressed = None;
    }

    /// The row of the pressed song among `tracks`, the whole of `album`. It is told once.
    pub fn point_out(&mut self, album: &ItemId, tracks: &[Track]) -> Option<usize> {
        let sought = self.sought.as_ref()?;
        if sought.album_id.as_ref() != Some(album) || tracks.is_empty() {
            return None;
        }
        let sought = self.sought.take()?;
        logic::song::place(&sought, tracks)
    }

    /// Drops everything found on the account in use before.
    fn forget(&mut self, cx: &mut Context<Self>) {
        self.answers.clear();
        self.broken.clear();
        self.urgent.clear();
        self.finding = None;
        self.pressed = None;
        self.sought = None;
        self.advance(cx);
        cx.notify();
    }

    /// Puts `song` before the others that wait to be looked up.
    fn hurry(&mut self, song: &SongRef, cx: &mut Context<Self>) {
        let known = self.answers.contains_key(song) || self.broken.contains(song);
        if known || self.finding.as_ref().is_some_and(|(at, _)| at == song) {
            return;
        }
        self.urgent.retain(|waiting| waiting != song);
        self.urgent.push_front(song.clone());
        self.advance(cx);
    }

    /// Looks up the next song unless a lookup is under way.
    fn advance(&mut self, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return;
        }
        let waits =
            |song: &SongRef| !self.answers.contains_key(song) && !self.broken.contains(song);
        let next = (self.urgent.iter().chain(&self.shown)).find(|song| waits(song));
        let Some(song) = next.cloned() else {
            return self.urgent.clear();
        };
        let session = self.session.read(cx);
        let (Some(provider), Some(api)) = (session.provider(), session.client()) else {
            return;
        };
        let features = session.features_of(Shelf::Streaming).clone();
        let asked = song.clone();
        let task = self.io.load(
            async move { song_on(&asked, &*provider, &*api, &features).await },
            {
                let song = song.clone();
                move |this: &mut Self, found, cx| this.take_in(song, found, cx)
            },
            cx,
        );
        self.urgent.retain(|waiting| *waiting != song);
        self.finding = Some((song, task));
    }

    fn take_in(
        &mut self,
        song: SongRef,
        found: anyhow::Result<Option<Track>>,
        cx: &mut Context<Self>,
    ) {
        self.finding = None;
        let pressed = self.pressed.as_ref() == Some(&song);
        match found {
            Ok(found) => {
                self.answers.insert(song.clone(), found.clone());
                if self.resting.as_ref() == Some(&song) {
                    self.read_ahead(&song, true, cx);
                }
                if pressed {
                    self.arrive(&song, found, cx);
                }
            }
            Err(error) => {
                log::warn!("friends: cannot look a song up: {error:#}");
                self.broken.insert(song);
                if pressed {
                    self.pressed = None;
                    Toasts::show(Outcome::Failed, "toast-friend-failed", cx);
                }
            }
        }
        self.advance(cx);
        cx.notify();
    }

    /// Hands the app the pressed `song` to open, or says the provider does not have it.
    fn arrive(&mut self, song: &SongRef, found: Option<Track>, cx: &mut Context<Self>) {
        self.pressed = None;
        match found {
            Some(track) => {
                self.sought = Some(track.clone());
                cx.emit(SongFound(track));
                cx.notify();
            }
            None => Toasts::about(
                Outcome::Info,
                "toast-friend-song-missing",
                song.title.clone(),
                cx,
            ),
        }
    }

    fn read_ahead(&self, song: &SongRef, resting: bool, cx: &mut Context<Self>) {
        let found = self.answers.get(song).and_then(Option::as_ref);
        let Some(album) = found.and_then(|track| track.album_id.clone()) else {
            return;
        };
        Ahead::global(cx).update(cx, |ahead, cx| {
            ahead.rest(Peek::Album(album), Spot::Link, resting, cx);
        });
    }
}
