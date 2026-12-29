use std::collections::HashSet;

use anyhow::Result;
use archive::history::{Applied, Edit, Row, Store, now, remember};
use gpui::{App, Context, Entity, Task};
use logic::history::{LOCAL_LIMIT, dedupe, merge_recent};
use music::{PlayedFrom, Plays, Track, TrackId};
use storage::Database;

use crate::playback::PlaybackEvent;
use crate::{
    Io, Outcome, Playback, Session, SessionEvent, SessionState, Toast, Toasts, Whence, join,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryState {
    Loading,
    Ready,
    Failed,
}

/// How far the account's own history has been read past its newest page, which is all a refresh
/// reads again.
struct Paging {
    /// The account the pages are of.
    scope: String,
    /// The plays read past the newest page as the list was scrolled to its end, newest first.
    older: Vec<Track>,
    /// Where the page after the last one read starts, while there is one.
    next: Option<String>,
}

/// A play removed while the Removed toast is up, kept so its Undo can put the play back.
struct Removal {
    scope: String,
    track: Box<Track>,
    rows: Vec<Row>,
}

pub struct History {
    session: Entity<Session>,
    playback: Entity<Playback>,
    store: Store,
    io: Io,
    state: HistoryState,
    tracks: Vec<Track>,
    pending: Vec<Track>,
    active: Option<(String, TrackId)>,
    task: Option<Task<()>>,
    /// How far the provider's own history has been read.
    paging: Option<Paging>,
    /// Reads the next page of the provider's own history.
    reading: Option<Task<()>>,
    /// Edits waiting for the batch under way to finish.
    edits: Vec<Edit>,
    writing: Option<Task<()>>,
    /// Plays removed since the Removed toast went up, which its Undo puts back.
    removals: Vec<Removal>,
    /// The Removed toast, while it may still be up.
    removal_toast: Option<usize>,
    /// Bumped whenever the list is reset, so a removal that lands afterwards offers no undo
    /// and is not put back into a list that was cleared.
    era: u64,
}

impl History {
    pub fn new(
        session: Entity<Session>,
        playback: Entity<Playback>,
        database: Database,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn | SessionEvent::Reconnected => this.refresh(cx),
            SessionEvent::SignedOut => this.reset(cx),
            SessionEvent::LocalChanged => this.refresh(cx),
            SessionEvent::WentOffline => {}
        })
        .detach();
        cx.subscribe(&playback, |this, _, event, cx| match event {
            PlaybackEvent::StartedPlayback => this.record(cx),
            PlaybackEvent::EndedPlayback => this.active = None,
            PlaybackEvent::Paused | PlaybackEvent::Seeked => {}
        })
        .detach();

        let mut history = Self {
            session,
            playback,
            store: Store::new(database),
            io,
            state: HistoryState::Ready,
            tracks: Vec::new(),
            pending: Vec::new(),
            active: None,
            task: None,
            paging: None,
            reading: None,
            edits: Vec::new(),
            writing: None,
            removals: Vec::new(),
            removal_toast: None,
            era: 0,
        };
        history.refresh(cx);
        history
    }

    pub fn state(&self) -> &HistoryState {
        &self.state
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// How often the listener played the song `id` as far as the kept history goes, and when
    /// last, as a Unix time. `None` for a song the history does not hold.
    pub fn plays_of(&self, id: &TrackId) -> Option<(usize, i64)> {
        let mut plays = self
            .tracks
            .iter()
            .filter(|track| track.id.as_ref() == Some(id))
            .filter_map(|track| track.added_at);
        let first = plays.next()?;
        Some(plays.fold((1, first), |(count, last), at| (count + 1, last.max(at))))
    }

    /// Whether the provider holds older plays than the list shows.
    pub fn has_more(&self) -> bool {
        self.paging
            .as_ref()
            .is_some_and(|paging| paging.next.is_some())
    }

    /// Reads the provider's next page of older plays into the list, unless a read is under way
    /// or the oldest play is in. A page of plays the list already holds adds nothing.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        if self.reading.is_some() || self.task.is_some() {
            return;
        }
        let Some(paging) = &self.paging else {
            return;
        };
        let Some(next) = paging.next.clone() else {
            return;
        };
        let session = self.session.read(cx);
        let Some(client) = session.client() else {
            return;
        };
        let provider = session.provider_slug();
        let scope = paging.scope.clone();
        let read = scope.clone();
        let store = self.store.clone();
        let io = self.io.clone();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let page =
                join(io.spawn(async move { client.recently_played_page(Some(&next)).await })).await;
            let page = match page {
                Ok(mut plays) => io
                    .spawn_blocking(move || {
                        let kept = remember(&store, &read, provider, &mut plays);
                        (plays, kept)
                    })
                    .await
                    .map_err(anyhow::Error::from),
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                this.reading = None;
                if this
                    .paging
                    .as_ref()
                    .is_none_or(|paging| paging.scope != scope)
                {
                    return;
                }
                let (plays, kept) = match page {
                    Ok(page) => page,
                    Err(error) => {
                        log::warn!("history: cannot load older plays: {error:#}");
                        // The end of the list asks again on every frame, so a failed page
                        // ends the reading until the history is loaded anew.
                        if let Some(paging) = &mut this.paging {
                            paging.next = None;
                        }
                        return;
                    }
                };
                for track in kept {
                    this.put_back(track);
                }
                let mut seen: HashSet<TrackId> = this
                    .tracks
                    .iter()
                    .filter_map(|track| track.id.clone())
                    .collect();
                let room = LOCAL_LIMIT.saturating_sub(this.tracks.len());
                let fresh: Vec<Track> = plays
                    .tracks
                    .into_iter()
                    .filter(|track| track.id.as_ref().is_some_and(|id| seen.insert(id.clone())))
                    .take(room)
                    .collect();
                this.tracks.extend(fresh.iter().cloned());
                this.tracks.truncate(LOCAL_LIMIT);
                if let Some(paging) = &mut this.paging {
                    paging.next = plays.next.filter(|_| this.tracks.len() < LOCAL_LIMIT);
                    paging.older.extend(fresh);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Removes one play and offers to put it back. A play no longer in the list, such as one
    /// removed a moment ago, is left alone.
    pub fn remove(&mut self, track: &Track, cx: &mut Context<Self>) {
        if track.id.is_none() || track.added_at.is_none() {
            return;
        }
        let Some(scope) = self.scope(cx) else {
            return;
        };
        let same = |held: &Track| held.id == track.id && held.added_at == track.added_at;
        let Some(at) = self.tracks.iter().position(same) else {
            return;
        };
        let track = self.tracks.remove(at);
        self.pending.retain(|held| !same(held));
        cx.notify();
        self.write(
            Edit::Remove {
                scope,
                track: Box::new(track),
            },
            cx,
        );
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else {
            return;
        };
        self.reset(cx);
        self.write(Edit::Wipe(scope), cx);
    }

    /// Queues an edit, and starts a batch unless one is under way.
    fn write(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.edits.push(edit);
        if self.writing.is_none() {
            self.flush(cx);
        }
    }

    /// Runs every queued edit as one batch, then the edits queued meanwhile.
    fn flush(&mut self, cx: &mut Context<Self>) {
        let edits = std::mem::take(&mut self.edits);
        if edits.is_empty() {
            self.writing = None;
            return;
        }
        let store = self.store.clone();
        let io = self.io.clone();
        let era = self.era;
        self.writing = Some(cx.spawn(async move |this, cx| {
            let applied = io
                .spawn_blocking(move || {
                    edits
                        .into_iter()
                        .map(|edit| store.apply(edit))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                match applied {
                    Ok(applied) => this.applied(applied, era, cx),
                    Err(error) => log::warn!("history: write task failed: {error}"),
                }
                this.flush(cx);
            })
            .ok();
        }));
    }

    /// Takes in a finished batch. Removals offer an undo, and a removal that failed puts its
    /// play back, unless the list was reset since the batch started.
    fn applied(&mut self, applied: Vec<Applied>, era: u64, cx: &mut Context<Self>) {
        let current = era == self.era;
        let mut removed = Vec::new();
        for done in applied {
            match done {
                Applied::Removed {
                    scope,
                    track,
                    rows: Ok(rows),
                } => {
                    if current {
                        removed.push(Removal { scope, track, rows });
                    }
                }
                Applied::Removed {
                    scope,
                    track,
                    rows: Err(error),
                } => {
                    log::warn!("history: cannot remove a play: {error:#}");
                    if current && self.scope(cx).as_deref() == Some(scope.as_str()) {
                        self.put_back(*track);
                        cx.notify();
                    }
                    failed("toast-history-remove-failed", &error, cx);
                }
                Applied::Restored(Err(error)) => {
                    log::warn!("history: cannot restore plays: {error:#}");
                    failed("toast-history-restore-failed", &error, cx);
                    self.refresh(cx);
                }
                Applied::Wiped(Err(error)) => {
                    log::warn!("history: cannot clear plays: {error:#}");
                    failed("toast-history-clear-failed", &error, cx);
                    self.refresh(cx);
                }
                Applied::Restored(Ok(())) | Applied::Wiped(Ok(())) => {}
            }
        }
        if !removed.is_empty() {
            self.offer_undo(removed, cx);
        }
    }

    /// Shows the Removed toast, or keeps the one already up and restarts its clock, so one
    /// Undo puts back everything removed while it was up.
    fn offer_undo(&mut self, removed: Vec<Removal>, cx: &mut Context<Self>) {
        let toasts = Toasts::entity(cx);
        let up = self
            .removal_toast
            .filter(|id| toasts.read(cx).shown().iter().any(|toast| toast.id == *id));
        if up.is_none() {
            self.removals.clear();
        }
        self.removals.extend(removed);

        let history = cx.entity().downgrade();
        let toast = Toast::new(Outcome::Plain, "toast-history-removed")
            .count(self.removals.len())
            .undo(move |cx| {
                history.update(cx, |history, cx| history.undo(cx)).ok();
            });
        match up {
            Some(id) => Toasts::settle(id, toast, cx),
            None => self.removal_toast = Some(Toasts::post(toast, cx)),
        }
    }

    /// Puts back every play the Removed toast reports. Plays of an account no longer signed in
    /// go back into its log without touching the list on screen.
    fn undo(&mut self, cx: &mut Context<Self>) {
        self.removal_toast = None;
        let scope = self.scope(cx);
        let mut rows = Vec::new();
        for removal in std::mem::take(&mut self.removals) {
            if scope.as_deref() == Some(removal.scope.as_str()) {
                self.put_back(*removal.track);
            }
            rows.extend(removal.rows);
        }
        cx.notify();
        if !rows.is_empty() {
            self.write(Edit::Restore(rows), cx);
        }
    }

    /// Puts a play back into the list where its time places it. A play the list already holds
    /// is left alone, and one put back during a refresh survives it.
    fn put_back(&mut self, track: Track) {
        if self
            .tracks
            .iter()
            .any(|held| held.id == track.id && held.added_at == track.added_at)
        {
            return;
        }
        let at = self
            .tracks
            .iter()
            .position(|held| held.added_at < track.added_at)
            .unwrap_or(self.tracks.len());
        if self.task.is_some() {
            self.pending.push(track.clone());
        }
        self.tracks.insert(at, track);
        self.state = HistoryState::Ready;
    }

    /// Drops the list and loads it again, so the page shows its skeleton until the plays land.
    /// A load already under way is left to finish and fills the list in its place.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.tracks.clear();
        self.paging = None;
        self.reading = None;
        self.state = HistoryState::Loading;
        cx.notify();
        self.refresh(cx);
    }

    /// Loads the plays again and keeps the list on screen until they land, which is how the
    /// history picks up plays from other devices in the background. An empty list shows the plays
    /// logged here while the provider is still asked for its own. A provider that dates its
    /// plays has them kept in the log, so they stay after the provider forgets them.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Some(scope) = self.scope(cx) else {
            return self.reset(cx);
        };
        let store = self.store.clone();
        let io = self.io.clone();
        // The provider's own cross-device recently played folds in here.
        let client = self.session.read(cx).client();
        let provider = self.session.read(cx).provider_slug();
        // A reload is loading already, and shows that until the provider has answered.
        let peek = self.tracks.is_empty() && self.state != HistoryState::Loading;
        // A refresh with something to show must not blank the list back to a skeleton.
        if self.tracks.is_empty() {
            self.state = HistoryState::Loading;
            cx.notify();
        }

        let read = scope.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            if peek && client.is_some() {
                let (store, read) = (store.clone(), read.clone());
                let logged = io.spawn_blocking(move || store.load(&read)).await;
                let shown = this.update(cx, |this, cx| match logged {
                    Ok(Ok(logged)) if !logged.is_empty() => {
                        let mut plays = this.pending.clone();
                        plays.extend(logged);
                        dedupe(&mut plays);
                        this.tracks = plays;
                        this.state = HistoryState::Ready;
                        cx.notify();
                    }
                    // The whole load that follows tells of a failure.
                    _ => {}
                });
                if shown.is_err() {
                    return;
                }
            }
            let recent = match client {
                Some(client) => {
                    join(io.spawn(async move { client.recently_played_page(None).await })).await
                }
                None => Ok(Plays::default()),
            };
            let (loaded, recent) = io
                .spawn_blocking(move || {
                    let mut recent = recent;
                    if let Ok(plays) = &mut recent {
                        remember(&store, &read, provider, plays);
                    }
                    (store.load(&read), recent)
                })
                .await
                .unwrap_or_else(|error| (Err(error.into()), Ok(Plays::default())));
            this.update(cx, |this, cx| {
                this.task = None;
                let recent = this.page_in(&scope, recent);
                match loaded {
                    Ok(tracks) => {
                        let mut plays = std::mem::take(&mut this.pending);
                        match plays.is_empty() {
                            true => plays = tracks,
                            false => plays.extend(tracks),
                        }
                        dedupe(&mut plays);
                        this.tracks = merge_recent(recent, plays, LOCAL_LIMIT);
                        this.state = HistoryState::Ready;
                    }
                    Err(error) => {
                        log::warn!("history: cannot load plays: {error:#}");
                        this.state = HistoryState::Failed;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Adds the track now playing to the history and tells its provider. A radio station is no
    /// song, so it is never recorded.
    fn record(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else {
            return;
        };
        let Some(mut track) = self.playback.read(cx).track().cloned() else {
            return;
        };
        let Some(track_id) = track.id.clone().filter(|id| !id.is_station()) else {
            // the song played before the station counts again once it comes back
            self.active = None;
            return;
        };
        let Some(provider) = self.session.read(cx).track_slug(&track_id) else {
            return;
        };
        let key = (provider.to_owned(), track_id.clone());
        if self.active.as_ref() == Some(&key) {
            return;
        }
        self.active = Some(key);

        let played_at = now();
        track.added_at = Some(played_at / 1_000);
        // the oldest play goes first, so a full list never grows its buffer to take the newest
        self.tracks.truncate(LOCAL_LIMIT.saturating_sub(1));
        self.tracks.insert(0, track.clone());
        if self.task.is_some() {
            self.pending.push(track.clone());
        }
        self.state = HistoryState::Ready;
        cx.notify();

        self.report(&track_id, cx);

        let store = self.store.clone();
        let provider = provider.to_owned();
        self.io.spawn(async move {
            let saved = tokio::task::spawn_blocking(move || {
                store.save(&scope, &provider, &track, played_at)
            })
            .await;
            match saved {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("history: cannot save a play: {error:#}"),
                Err(error) => log::warn!("history: save task failed: {error}"),
            }
        });
    }

    /// Reports the play to the provider that owns the track, fire-and-forget. A failure is
    /// logged and dropped, never touching what the listener hears.
    fn report(&self, track_id: &TrackId, cx: &Context<Self>) {
        let Some(track_id) = track_id.provider().map(str::to_owned) else {
            return;
        };
        let Some(client) = self.session.read(cx).client() else {
            return;
        };
        let from = self
            .playback
            .read(cx)
            .origin(cx)
            .filter(|origin| matches!(origin.whence, Whence::Playlist | Whence::Station))
            .map(|origin| (origin.whence, origin.id.to_string()));
        self.io.spawn(async move {
            let from = from.as_ref().map(|(whence, id)| match whence {
                Whence::Station => PlayedFrom::Station(id),
                _ => PlayedFrom::Playlist(id),
            });
            if let Err(error) = client.report_play(&track_id, from).await {
                log::warn!("history: cannot report the play to the provider: {error:#}");
            }
        });
    }

    fn scope(&self, cx: &Context<Self>) -> Option<String> {
        let session = self.session.read(cx);
        let SessionState::SignedIn(profile) = session.state() else {
            return None;
        };
        let provider = match session.local_only() {
            true => session.local_slug(),
            false => session.provider_slug()?,
        };
        Some(format!("{provider}:{}", profile.id))
    }

    /// Takes in the provider's newest page of plays and returns every play of its history the
    /// list shows, the older ones read before included, since a refresh reads only that page.
    /// Plays elsewhere that pushed more than a page between two refreshes leave a gap before
    /// the older ones, which the next load from scratch fills.
    fn page_in(&mut self, scope: &str, newest: Result<Plays>) -> Result<Vec<Track>> {
        let paging = self.paging.take().filter(|paging| paging.scope == scope);
        let newest = match newest {
            Ok(newest) => newest,
            Err(error) => {
                self.paging = paging;
                return Err(error);
            }
        };
        let paging = match paging {
            Some(paging) if !paging.older.is_empty() => paging,
            _ => Paging {
                scope: scope.to_owned(),
                older: Vec::new(),
                next: newest.next,
            },
        };
        let mut tracks = newest.tracks;
        tracks.extend(paging.older.iter().cloned());
        self.paging = Some(paging);
        Ok(tracks)
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.reading = None;
        self.paging = None;
        self.active = None;
        self.tracks.clear();
        self.pending.clear();
        self.removals.clear();
        self.era += 1;
        if let Some(id) = self.removal_toast.take() {
            Toasts::close(id, cx);
        }
        self.state = HistoryState::Ready;
        cx.notify();
    }
}

/// Shows that a change to the history failed, with the error below it.
fn failed(key: &'static str, error: &anyhow::Error, cx: &mut App) {
    Toasts::with_detail(Outcome::Failed, key, None, format!("{error:#}"), cx);
}
