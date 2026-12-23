use std::cell::RefCell;
use std::ops::Deref;
use std::rc::{Rc, Weak};

use anyhow::Result;
use gpui::{App, Context, Entity};
use logic::origin::Origin;
use logic::queue::{Fetched, Landing, Onward, Order, Request};
use logic::station::Station;
use music::connect::{QueuedTrack, Repeat, Shuffle};
use music::{Features, Track, TrackId};

use crate::{AppSettings, Outcome, Session, SessionEvent, Toast, Toasts};

mod view;
pub(crate) use logic::queue::Reach;
pub use logic::queue::{QueueKind, QueuePlacement, QueuePosition, QueueSections, QueueSlot, Stub};
pub use view::{QueueView, RemoteQueuePick};

/// A queue as it is saved for the next launch.
pub type Resume = logic::queue::Resume<Origin>;

/// What was taken out of the queue at once, and where it sat.
type Taken = logic::queue::Taken<Origin>;

/// What an Undo on a queue toast puts back. The toast's handler holds the only strong
/// reference, so the tracks are let go once the toast is, and taking them empties it.
type Snapshot<T> = Rc<RefCell<Option<T>>>;

/// A toast the queue posted with an Undo, and a weak handle on what that Undo puts back.
struct Reported<T> {
    toast: usize,
    undo: Weak<RefCell<Option<T>>>,
}

impl<T> Reported<T> {
    /// What the toast's Undo puts back, while the toast is still up and its Undo unused, so a
    /// change made meanwhile can join it.
    fn live(&self, cx: &mut App) -> Option<Snapshot<T>> {
        let shown = Toasts::entity(cx)
            .read(cx)
            .shown()
            .iter()
            .any(|toast| toast.id == self.toast);
        let snapshot = self.undo.upgrade().filter(|_| shown)?;
        let unused = snapshot.borrow().is_some();
        unused.then_some(snapshot)
    }
}

/// The play order as the app holds it. [`Order`] decides what plays when, and this entity adds
/// what an edit owes the rest of the app: a redraw, the queue saved for the next launch and the
/// Undo toasts. Reading goes straight through to the order.
pub struct Queue {
    order: Order<Origin>,
    /// The toast counting tracks removed one by one while it may still be up.
    removed: Option<Reported<Taken>>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
}

impl Deref for Queue {
    type Target = Order<Origin>;

    fn deref(&self) -> &Self::Target {
        &self.order
    }
}

impl Queue {
    pub fn new(
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedOut => this.edit(cx, Order::purge),
            SessionEvent::LocalChanged => this.refresh_local(cx),
            SessionEvent::SignedIn | SessionEvent::Reconnected | SessionEvent::WentOffline => {}
        })
        .detach();

        let kept = settings.read(cx);
        let mut order = Order::new(kept.shuffle());
        order.set_repeat(kept.repeat());
        order.set_autoplay(kept.radio());

        Self {
            order,
            removed: None,
            session,
            settings,
        }
    }

    /// Runs `edit` on the order. When it changed anything, the queue is saved and redrawn.
    fn edit<T>(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Order<Origin>) -> T) -> T {
        let before = self.order.revision();
        let answer = edit(&mut self.order);
        if self.order.revision() != before {
            self.remember(cx);
            cx.notify();
        }
        answer
    }

    /// Swaps in the rescanned tags of every local song in the queue, keeping its place.
    fn refresh_local(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let session = session.read(cx);
        let before = self.order.revision();
        self.order.refresh(|id| session.refreshed_local_track(id));
        if self.order.revision() != before {
            self.remember(cx);
            cx.notify();
        }
    }

    fn remember(&mut self, cx: &mut Context<Self>) {
        let resume = self
            .session
            .read(cx)
            .playback_slug()
            .and_then(|slug| self.order.record(slug));
        self.settings
            .update(cx, |settings, cx| settings.set_resume(resume, cx));
    }

    /// Turns shuffle on or off. A queue that already shuffles keeps the way it does.
    pub fn set_shuffle(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.order.shuffle() != on {
            self.set_shuffle_mode(on.into(), cx);
        }
    }

    /// Switches how the queue shuffles and remembers it for the next launch.
    pub fn set_shuffle_mode(&mut self, mode: Shuffle, cx: &mut Context<Self>) {
        if self.order.shuffle_mode() == mode {
            return;
        }
        self.settings
            .update(cx, |settings, cx| settings.set_shuffle(mode, cx));
        self.edit(cx, |order| order.set_shuffle_mode(mode));
    }

    /// Whether smart shuffle can mix recommendations into what plays, which takes a playlist or the
    /// saved songs of a provider that has some.
    pub fn mixes_smartly(&self, cx: &App) -> bool {
        self.order.smart_source().is_some_and(|source| {
            let session = self.session.read(cx);
            logic::smart::offered(session.features_of(source.shelf()))
        })
    }

    /// Switches the repeat mode and remembers it for the next launch.
    pub(crate) fn set_repeat(&mut self, repeat: Repeat, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.set_repeat(repeat, cx));
        self.edit(cx, |order| order.set_repeat(repeat));
    }

    /// Switches the similar songs behind the queue and remembers it for the next launch.
    pub(crate) fn set_autoplay(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |settings, cx| settings.set_radio(on, cx));
        self.edit(cx, |order| order.set_autoplay(on));
    }

    /// Follows `station`, which the queue was just started from.
    pub(crate) fn follow(&mut self, station: Station<Origin>, cx: &mut Context<Self>) {
        self.edit(cx, |order| order.follow(station));
    }

    /// Makes the request for more songs the order wants, to a provider with `features`.
    pub(crate) fn ask(
        &mut self,
        features: &Features,
        cx: &mut Context<Self>,
    ) -> Option<Request<Origin>> {
        self.edit(cx, |order| order.ask(features))
    }

    /// Takes the answer to a request for more songs.
    pub(crate) fn land(
        &mut self,
        request: Request<Origin>,
        answer: Result<Fetched>,
        cx: &mut Context<Self>,
    ) -> Landing<Origin> {
        self.edit(cx, |order| order.land(request, answer))
    }

    /// Restores a saved queue. A queue saved by an older version has one origin for all of it,
    /// which goes to every track except the ones queued by hand.
    pub(crate) fn revive(&mut self, resume: Resume, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, |order| order.revive(resume))
    }

    /// Swaps in the copy `fresh` gives for each track it knows, keeping every entry's place.
    pub(crate) fn refresh<'a>(
        &mut self,
        fresh: impl Fn(&TrackId) -> Option<&'a Track>,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, |order| order.refresh(fresh));
    }

    /// Drops the coming songs `uids` for good, keeping the current track and what already played.
    pub(crate) fn leave_out(&mut self, uids: &[String], cx: &mut Context<Self>) {
        self.edit(cx, |order| order.leave_out(uids));
    }

    /// Drops every occurrence of `ids` and says whether the current track was one of them.
    pub fn remove_tracks(&mut self, ids: &[TrackId], cx: &mut Context<Self>) -> bool {
        self.edit(cx, |order| order.remove_tracks(ids))
    }

    /// Drops everything queued and the station behind it, keeping the suggestions, and posts a toast
    /// whose Undo puts it back. Every clear gets a toast and an Undo of its own.
    pub fn clear_upcoming(&mut self, cx: &mut Context<Self>) {
        let removed = self.edit(cx, Order::clear_upcoming);
        if removed.is_empty() {
            return;
        }
        let snapshot = Rc::new(RefCell::new(Some(removed)));
        let toast = Self::undo_toast(
            Toast::new(Outcome::Plain, "toast-queue-cleared"),
            snapshot,
            cx,
        );
        Toasts::post(toast, cx);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, Order::reset)
    }

    /// Makes `tracks` the queue, all of them queued from `origin`, and plays the one at `index`.
    pub fn start(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        origin: Option<Origin>,
        cx: &mut Context<Self>,
    ) -> Option<Track> {
        self.edit(cx, |order| order.start(tracks, index, origin))
    }

    /// Applies a remote queue window while keeping the current entry and playback position.
    /// `reach` says how much of this queue the window stands for, so what lies beyond it stays.
    /// The suggestions are reported like any other song, so one the window no longer names is
    /// gone like any other too.
    pub(crate) fn replace_remote(
        &mut self,
        past: Vec<(Track, QueuedTrack)>,
        current: Option<QueuedTrack>,
        upcoming: Vec<(Track, QueuedTrack)>,
        reach: Reach,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, |order| {
            order.replace_remote(past, current, upcoming, reach)
        });
    }

    /// Makes `tracks` what plays after the current track, as a Sonora Session shares it, each
    /// with whether it was queued by hand. The rest of the collection here plays on after them.
    pub(crate) fn share_upcoming(&mut self, tracks: Vec<(Track, bool)>, cx: &mut Context<Self>) {
        self.edit(cx, |order| order.share_upcoming(tracks));
    }

    /// Inserts hand-queued tracks at `placement`, keeping their order and provenance.
    pub fn insert(
        &mut self,
        tracks: impl IntoIterator<Item = Track>,
        origin: Option<Origin>,
        placement: QueuePlacement,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, |order| order.insert(tracks, origin, placement));
    }

    /// Moves a song to `gap`. Landing inside or right after the hand-queued run joins it and
    /// leaving that run leaves it, and a suggestion dragged ahead of the queue's end becomes part
    /// of the queue, so the next radio refill keeps it.
    pub fn move_upcoming_to_gap(&mut self, from: usize, gap: usize, cx: &mut Context<Self>) {
        self.edit(cx, |order| order.move_upcoming_to_gap(from, gap));
    }

    /// Moves the songs at `rows` together to `gap`, keeping their order, for a drag that
    /// picked several rows.
    pub fn move_upcoming_to_gap_many(
        &mut self,
        rows: &[usize],
        gap: usize,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, |order| order.move_upcoming_to_gap_many(rows, gap));
    }

    /// Removes a played or upcoming song or suggestion, retaining its position for Undo.
    pub fn remove(&mut self, position: QueuePosition, cx: &mut Context<Self>) {
        let Some(taken) = self.edit(cx, |order| order.remove(position)) else {
            return;
        };
        self.report_removal(taken, cx);
    }

    /// Adds a removed track to the toast that reports removals, or posts a new one once the
    /// last has gone. Every removal restarts its clock.
    fn report_removal(&mut self, taken: Taken, cx: &mut Context<Self>) {
        let live = self
            .removed
            .as_ref()
            .and_then(|reported| Some((reported.toast, reported.live(cx)?)));
        match live {
            Some((id, snapshot)) => {
                if let Some(removed) = snapshot.borrow_mut().as_mut() {
                    removed.join(taken);
                }
                let toast = Self::removal_toast(snapshot, cx);
                Toasts::settle(id, toast, cx);
            }
            None => {
                let snapshot = Rc::new(RefCell::new(Some(taken)));
                let undo = Rc::downgrade(&snapshot);
                let toast = Self::removal_toast(snapshot, cx);
                let toast = Toasts::post(toast, cx);
                self.removed = Some(Reported { toast, undo });
            }
        }
    }

    /// The toast for tracks removed one by one, naming one and counting several. Its Undo hands
    /// `snapshot` back to the queue once.
    fn removal_toast(snapshot: Snapshot<Taken>, cx: &mut Context<Self>) -> Toast {
        let toast = match snapshot.borrow().as_ref() {
            Some(only) if only.len() == 1 => {
                Toast::new(Outcome::Plain, "toast-queue-removed-track")
                    .name(only.name().unwrap_or_default().to_owned())
            }
            removed => Toast::new(Outcome::Plain, "toast-queue-removed-tracks")
                .count(removed.map_or(0, Taken::len)),
        };
        Self::undo_toast(toast, snapshot, cx)
    }

    /// Builds the same one-shot Undo for clearing a queue and removing individual songs.
    fn undo_toast(toast: Toast, snapshot: Snapshot<Taken>, cx: &mut Context<Self>) -> Toast {
        let queue = cx.entity().downgrade();
        toast.undo(move |cx| {
            let Some(removed) = snapshot.borrow_mut().take() else {
                return;
            };
            queue
                .update(cx, |queue, cx| queue.put_back(removed, cx))
                .ok();
        })
    }

    /// Restores removals newest first, clamping positions to today's queue. Occurrences already
    /// played and recommendations from a replaced batch are not restored.
    fn put_back(&mut self, removed: Taken, cx: &mut Context<Self>) {
        self.edit(cx, |order| order.put_back(removed));
    }

    /// Moves on to the next song the provider streams, going round when the whole queue repeats.
    pub(crate) fn skip(&mut self, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, |order| order.skip(|_, _| true))
    }

    /// What follows the current song now that it ran out, or nothing while the queue waits for
    /// more songs. See [`Order::ended`].
    pub(crate) fn ended(&mut self, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, |order| order.ended(|_, _| true))
    }

    /// How a queue that ran out goes on. See [`Order::go_on`].
    pub(crate) fn go_on(&mut self, cx: &mut Context<Self>) -> Option<Onward> {
        self.edit(cx, |order| order.go_on(|_, _| true))
    }

    /// Puts the last song in history when the queue runs out, leaving nothing as now playing.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        self.edit(cx, Order::finish);
    }

    /// Starts the queue over from its first song that can play.
    pub(crate) fn restart(&mut self, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, |order| order.restart(|_, _| true))
    }

    pub fn previous(&mut self, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, Order::previous)
    }

    /// Selects a song in play order. Replaying history queues the interrupted songs first;
    /// selecting the collection preserves manual additions, while selecting a suggestion skips them.
    pub fn select(&mut self, position: QueuePosition, cx: &mut Context<Self>) -> Option<Track> {
        self.edit(cx, |order| order.select(position))
    }
}
