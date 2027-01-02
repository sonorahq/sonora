use std::cell::RefCell;
use std::ops::Deref;
use std::rc::{Rc, Weak};

use crate::Origin;
use anyhow::Result;
use gpui::{App, Context, Entity};
use logic::queue::{Fetched, Landing, Onward, Order, Request};
use logic::station::Station;
use music::connect::{QueuedTrack, Repeat, Shuffle};
use music::{Features, Track, TrackId};

use crate::session::AccountRemoved;
use crate::{AppSettings, Outcome, Session, SessionEvent, Toast, Toasts};

mod kept;
mod view;
pub(crate) use kept::{KeptQueues, Owner};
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

/// Whose the songs in the queue are, which decides what an edit is saved over.
enum Hold {
    /// Nobody's yet. The first song queued makes it the queue of whoever is listening then.
    Vacant,
    /// Songs of this computer that play on after the account they were queued under was left.
    /// They are saved with that account's queue, so they never replace the next one's.
    Passing,
    Owned(Owner),
}

/// The play order as the app holds it. [`Order`] decides what plays when, and this entity adds
/// what an edit owes the rest of the app: a redraw, the queue saved for the next launch and the
/// Undo toasts. Reading goes straight through to the order.
pub struct Queue {
    order: Order<Origin>,
    hold: Hold,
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
        cx.subscribe(&session, |this, _, event, cx| {
            if let SessionEvent::LocalChanged = event {
                this.refresh_local(cx);
            }
        })
        .detach();
        cx.subscribe(&session, |this, _, AccountRemoved(slug), cx| {
            this.settings
                .update(cx, |settings, cx| settings.forget_queues(slug, cx));
        })
        .detach();

        let kept = settings.read(cx);
        let mut order = Order::new(kept.shuffle());
        order.set_repeat(kept.repeat());
        order.set_autoplay(kept.radio());

        Self {
            order,
            hold: Hold::Vacant,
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

    /// Saves the queue for its owner to come back to. Songs passing through are left unsaved.
    fn remember(&mut self, cx: &mut Context<Self>) {
        let owner = match &self.hold {
            Hold::Owned(owner) => owner.clone(),
            Hold::Passing => {
                if self.order.is_empty() {
                    self.hold = Hold::Vacant;
                }
                return;
            }
            Hold::Vacant if self.order.is_empty() => return,
            Hold::Vacant => {
                let Some(owner) = self.session.read(cx).queue_owner() else {
                    return;
                };
                self.hold = Hold::Owned(owner.clone());
                owner
            }
        };
        let resume = self.order.record(&owner.provider);
        self.settings
            .update(cx, |settings, cx| settings.set_resume(owner, resume, cx));
    }

    /// Sets the queue aside as its account is left. Only the songs of this computer stay, so one
    /// that is playing plays on.
    pub(crate) fn leave(&mut self, cx: &mut Context<Self>) {
        let owned = matches!(self.hold, Hold::Owned(_));
        if owned {
            self.settings
                .update(cx, |settings, cx| settings.park_queue(cx));
        }
        self.order.purge();
        self.hold = match std::mem::replace(&mut self.hold, Hold::Vacant) {
            _ if self.order.is_empty() => Hold::Vacant,
            Hold::Owned(_) => Hold::Passing,
            hold => hold,
        };
        cx.notify();
    }

    /// Whether the queue is still that of someone other than who is listening now. A sign-in over
    /// an account that was out of reach replaces it with no word that it was left.
    pub(crate) fn is_foreign(&self, cx: &App) -> bool {
        let (Hold::Owned(held), Some(owner)) = (&self.hold, self.session.read(cx).queue_owner())
        else {
            return false;
        };
        !held.fits(&owner) || !self.settings.read(cx).live_queue_fits(&owner)
    }

    /// Brings back the queue of whoever is listening now, an empty one if they left none, and says
    /// whether it replaced what was here. A queue that is already theirs stays, and so does one
    /// they started before their account was open.
    /// With `playing` the current song sounds on, so the queue that comes back goes on from it,
    /// unless the two cannot be mixed and the saved one keeps waiting.
    pub(crate) fn enter(&mut self, playing: bool, cx: &mut Context<Self>) -> bool {
        let Some(owner) = self.session.read(cx).queue_owner() else {
            return false;
        };
        let passing = match &self.hold {
            // another account's queue is still to be left, which the session is about to say
            Hold::Owned(held) if !held.fits(&owner) => return false,
            Hold::Owned(_) => false,
            Hold::Vacant => self.order.is_empty(),
            Hold::Passing => true,
        };
        let saved = self
            .settings
            .read(cx)
            .queue_of(&owner)
            .filter(|_| passing)
            .cloned();
        let Some(mut saved) = saved else {
            // what passed through and does not sound is only the last account's
            let stray = matches!(self.hold, Hold::Passing) && !playing;
            self.hold = Hold::Owned(owner);
            if stray {
                self.order.clear();
                cx.notify();
            }
            self.remember(cx);
            return stray;
        };

        let current = self.order.current().filter(|_| playing).cloned();
        if playing {
            let Some(boarded) = self.board(saved) else {
                return false;
            };
            saved = boarded;
        }
        self.settings
            .update(cx, |settings, cx| settings.take_queue(&owner, cx));
        self.hold = Hold::Owned(owner);
        self.edit(cx, |order| {
            order.revive(saved);
            // the saved copy of the song that sounds knows less of it
            order.refresh(|id| {
                current
                    .as_ref()
                    .filter(|track| track.id.as_ref() == Some(id))
            });
        });
        true
    }

    /// `saved` going on from the current song. See [`kept::board`].
    fn board(&self, saved: Resume) -> Option<Resume> {
        let mut here = self.order.record(&saved.provider)?;
        let playing = here.current.take()?;
        let origin = playing.from.map(|index| here.origins.swap_remove(index));
        kept::board(saved, playing, origin)
    }

    // The Connect helpers in core take Order<logic::origin::Origin>. This order
    // carries desktop page information, so project the same windows from its iterators.
    pub(crate) fn lined_up(&self) -> usize {
        self.upcoming()
            .take(music::connect::UPCOMING_QUEUE_LIMIT)
            .take_while(|track| track.provider_id().is_some())
            .count()
    }

    pub(crate) fn recent_queue(&self) -> Vec<QueuedTrack> {
        let mut recent: Vec<_> = self
            .connect_previous()
            .rev()
            .take(music::connect::RECENT_QUEUE_LIMIT)
            .collect();
        recent.reverse();
        recent
    }

    pub(crate) fn chosen(&self) -> logic::connect::Chosen {
        let upcoming = self
            .upcoming_uids()
            .enumerate()
            .filter_map(|(index, uid)| {
                let kind = self.kind(QueuePosition::Upcoming(index))?;
                (kind != QueueKind::Suggested).then(|| (uid.to_owned(), kind))
            })
            .collect();
        (
            self.past_uids().map(str::to_owned).collect(),
            self.current_uid().map(str::to_owned),
            upcoming,
            self.shuffle_mode(),
        )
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
        if let Hold::Passing = self.hold {
            self.hold = Hold::Vacant;
        }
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

    /// Removes an upcoming song as another device asked, or everything queued without a `position`. The
    /// listener is at that device, so no toast shows here.
    pub(crate) fn remove_for(&mut self, position: Option<QueuePosition>, cx: &mut Context<Self>) {
        self.edit(cx, |order| match position {
            Some(position) => drop(order.remove(position)),
            None => drop(order.clear_upcoming()),
        });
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui::{AppContext as _, TestAppContext, TestBackgroundExecutorExt as _};
    use music::{
        AccountChoice, Identity, InputSource, MusicProvider, PromptSink, ProviderSession, SignIn,
    };

    use super::*;
    use crate::Io;

    const CHANNELS: [&str; 2] = ["one", "two"];

    /// One sign-in that acts as either of two channels.
    struct Channels {
        slug: &'static str,
        chosen: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl MusicProvider for Channels {
        fn name(&self) -> &'static str {
            self.slug
        }

        fn slug(&self) -> &'static str {
            self.slug
        }

        fn sign_in_options(&self) -> Vec<SignIn> {
            Vec::new()
        }

        fn stored(&self) -> bool {
            true
        }

        fn identities(&self) -> Vec<Identity> {
            let chosen = self.chosen.load(Ordering::Relaxed);
            let identity = |(index, id): (usize, &str)| Identity {
                account: AccountChoice {
                    id: id.to_owned(),
                    name: id.to_owned(),
                    detail: None,
                },
                active: index == chosen,
            };
            CHANNELS.into_iter().enumerate().map(identity).collect()
        }

        fn choose_identity(&self, id: &str) -> Result<()> {
            let chosen = CHANNELS.iter().position(|channel| *channel == id);
            self.chosen.store(chosen.unwrap(), Ordering::Relaxed);
            Ok(())
        }

        async fn restore(&self) -> Result<Option<ProviderSession>> {
            std::future::pending().await
        }

        async fn sign_in(
            &self,
            _: SignIn,
            _: PromptSink,
            _: InputSource,
        ) -> Result<ProviderSession> {
            anyhow::bail!("the channels never sign in")
        }

        fn sign_out(&self) {}
    }

    #[gpui::test]
    fn connect_keeps_the_queue_window_and_stops_at_local_files(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let settings = cx.new(|_| AppSettings::kept_in(root.path()));
        let local = Arc::new(Channels {
            slug: "local",
            chosen: AtomicUsize::new(0),
        });
        let session =
            cx.new(|cx| Session::new(Vec::new(), local, settings.clone(), Io::new().unwrap(), cx));
        let queue = cx.new(|cx| Queue::new(session, settings, cx));
        queue.update(cx, |queue, _| {
            let provider = |id: &str| Track {
                id: Some(TrackId::Provider(id.to_owned())),
                playable: true,
                ..Track::default()
            };
            let local = Track {
                id: Some(TrackId::Local("/music/fixture.flac".into())),
                playable: true,
                ..Track::default()
            };
            let rows = vec![
                provider("a"),
                provider("b"),
                provider("c"),
                provider("d"),
                local,
                provider("e"),
            ];
            let mut core = Order::new(false);
            core.start(rows.clone(), 2, Some(logic::origin::Origin::saved()));
            queue.order.start(rows, 2, Some(Origin::saved()));
            assert_eq!(queue.lined_up(), logic::connect::lined_up(&core));
            assert_eq!(queue.lined_up(), 1);
            let ids =
                |songs: Vec<QueuedTrack>| songs.into_iter().map(|song| song.id).collect::<Vec<_>>();
            assert_eq!(
                ids(queue.recent_queue()),
                ids(logic::connect::recent_queue(&core))
            );
            let (past, current, upcoming, shuffle) = queue.chosen();
            assert_eq!(past.len(), 2);
            assert_eq!(current.as_deref(), queue.current_uid());
            assert_eq!(upcoming.len(), 3);
            assert_eq!(shuffle, core.shuffle_mode());
            let before = queue.chosen();
            queue.order.select(QueuePosition::Upcoming(0));
            assert_ne!(queue.chosen(), before);
        });
    }

    #[gpui::test]
    fn each_channel_of_a_sign_in_keeps_its_own_queue(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().unwrap();
        let settings = cx.new(|cx| {
            let mut settings = AppSettings::kept_in(root.path());
            settings.set_provider(Some("channels"), cx);
            settings.set_offline_mode(true, cx);
            settings
        });
        let provider = |slug| -> Arc<dyn MusicProvider> {
            Arc::new(Channels {
                slug,
                chosen: AtomicUsize::new(0),
            })
        };
        let session = cx.new(|cx| {
            let io = Io::new().unwrap();
            let local = provider("local");
            Session::new(vec![provider("channels")], local, settings.clone(), io, cx)
        });
        let queue = cx.new(|cx| Queue::new(session.clone(), settings, cx));
        let song = |id: &str| Track {
            id: Some(id.into()),
            ..Track::default()
        };
        let playing = |queue: &Queue| queue.current().and_then(|track| track.id.clone());

        session.update(cx, |session, cx| session.restore(cx));
        queue.update(cx, |queue, cx| {
            queue.enter(false, cx);
            queue.start(vec![song("a"), song("b")], 1, None, cx);
        });
        for (channel, expected) in [("two", None), ("one", Some(TrackId::from("b")))] {
            session.update(cx, |session, cx| {
                session.switch_identity("channels", channel, cx).unwrap();
            });
            queue.update(cx, |queue, cx| {
                // the session's change arrives before its word that the last account is left
                queue.enter(false, cx);
                queue.leave(cx);
                queue.enter(false, cx);
                assert_eq!(playing(queue), expected, "channel {channel}");
            });
        }
    }
}
