use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cli::commands::{
    self, Item, Kind, Level, OutputChoice, OutputCommand, PlaybackCommand, PlaylistCommand,
    ProviderCommand, QueueCommand, Request, SearchQuery, SessionCommand, Switch, Time, Watch,
};
use cli::wire::{
    self, Current, Failure, LyricsStatus, QueueEntry, QueueEntryKind, QueueSnapshot, Reply,
    SessionInfo, State, Value,
};
use futures::future;
use gpui::{App, Context, Entity, Subscription, Task};
use logic::links;
use logic::search::{self, Catalog};
use lyrics::romanize::{Romanizer, Scripts};
use music::link::Linked;
use music::{
    Encoding, Features, Found, ItemId, Lyrics as Sheet, LyricsHit, MediaKind, MusicApi,
    MusicProvider, RadioSeed, Track, TrackId,
};
use tokio::sync::{mpsc, oneshot};

use crate::{
    Addition, Hit, Io, Library, LibraryPart, LyricsState, Origin, Playback, PlaybackState,
    QueueKind, QueuePlacement, QueuePosition, Repeat, Session, SessionState, Shelf, Sonora, Whence,
    join, noted,
};

/// What `sonora current` calls the provider of a local file, the slug `sonora providers` gives it.
const LOCAL: &str = "local";

/// How often a watch looks again on its own, for the position it reports and for a change made
/// somewhere that does not go through `Playback`, such as the volume of a steered device.
const WATCH_TICK: Duration = Duration::from_secs(1);

/// Carries out what the command line asks of the running Sonora. Playback goes through
/// `Playback`, so a device steered over Connect is the one that obeys. A command that fetches
/// tracks first answers once they are queued, so a failure reaches the terminal.
pub struct Control {
    session: Entity<Session>,
    playback: Entity<Playback>,
    library: Entity<Library>,
    home: Option<gpui::WeakEntity<crate::Home>>,
    /// Queue commands and searches still fetching, each removing itself once it answers.
    pending: HashMap<u64, Task<()>>,
    issued: u64,
    /// A provider switch waiting for the session to settle before it answers.
    switching: Option<Switching>,
    /// Playlist lists asked for before the library had any to show.
    listing: Vec<oneshot::Sender<Reply>>,
    /// Command lines following what plays, as `sonora watch`.
    watchers: Vec<Watcher>,
    /// What keeps the watchers told, held only while there are any.
    watching: Option<([Subscription; 2], Task<()>)>,
    _session: Subscription,
    _library: Subscription,
}

/// A `sonora watch` and what it was last told.
struct Watcher {
    sink: mpsc::UnboundedSender<Reply>,
    /// Whether a new position alone is worth a line.
    position: bool,
    /// The state last sent, with the position left out unless `position`; `None` before the
    /// first line.
    told: Option<Option<Current>>,
}

/// A switch to the provider `slug`, answered once the session lands somewhere.
struct Switching {
    slug: String,
    name: &'static str,
    reply: oneshot::Sender<Reply>,
}

/// Where fetched tracks go: playing at once right after the current track, so the rest of
/// the queue follows them, or into the queue.
#[derive(Clone, Copy)]
enum Place {
    Now,
    Queue(QueuePlacement),
}

/// An item to queue, checked on the main thread and fetched on tokio.
enum Source {
    Path(PathBuf),
    /// A track already read from the local library, which needs no fetch.
    Track(Box<Track>),
    /// The link as typed, or a name for a local match, for the failure that names it, and what
    /// it points at.
    Link(String, Linked),
}

/// The tracks one item stands for, and the collection they came from.
struct Batch {
    tracks: Vec<Track>,
    origin: Option<Origin>,
}

/// Why an item could not be fetched, with the network error behind it for `Network` to hear.
struct Missed {
    failure: Failure,
    error: Option<anyhow::Error>,
}

impl Control {
    pub fn new(
        session: Entity<Session>,
        playback: Entity<Playback>,
        library: Entity<Library>,
        cx: &mut Context<Self>,
    ) -> Self {
        let _session = cx.observe(&session, |this, _, cx| {
            this.settle(cx);
            this.list_playlists(cx);
        });
        let _library = cx.observe(&library, |this, _, cx| this.list_playlists(cx));
        Self {
            session,
            playback,
            library,
            home: None,
            pending: HashMap::new(),
            issued: 0,
            switching: None,
            listing: Vec::new(),
            watchers: Vec::new(),
            watching: None,
            _session,
            _library,
        }
    }

    /// Read the same shelves the window draws without keeping the window's feed alive.
    pub fn set_home(&mut self, home: gpui::WeakEntity<crate::Home>) {
        self.home = Some(home);
    }

    fn home(&self, cx: &App) -> Vec<wire::HomeSection> {
        let Some(page) = self.home.as_ref().and_then(|home| home.upgrade()) else {
            return Vec::new();
        };
        let session = self.session.read(cx);
        let home = page.read(cx);
        let picks = home.quick_picks();
        let sections = home.sections();
        home_snapshot(
            session.state(),
            session.browsing_client().is_some(),
            picks.as_slice(),
            sections.as_slice(),
            |shelf, media, id| session.client_of(shelf)?.share_url(media, id),
        )
    }

    /// Follows what plays for a `sonora watch`: what plays now at once, then again on every
    /// change, until the command line hangs up and `sink` closes.
    pub fn watch(
        &mut self,
        watch: Watch,
        sink: mpsc::UnboundedSender<Reply>,
        cx: &mut Context<Self>,
    ) {
        self.watchers.push(Watcher {
            sink,
            position: watch.position,
            told: None,
        });
        if self.watching.is_none() {
            let ticks = self.playback.read(cx).ticks().clone();
            let observed = [
                cx.observe(&self.playback, |this, _, cx| this.tell(cx)),
                cx.observe(&ticks, |this, _, cx| this.tell(cx)),
            ];
            let ticking = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(WATCH_TICK).await;
                    if this.update(cx, |this, cx| this.tell(cx)).is_err() {
                        break;
                    }
                }
            });
            self.watching = Some((observed, ticking));
        }
        self.tell(cx);
    }

    /// Sends what plays to every watcher it changed for since its last line, and lets go of the
    /// ones that hung up. With none left, nothing follows playback any more.
    fn tell(&mut self, cx: &mut Context<Self>) {
        let now = current(self.playback.read(cx), cx);
        self.watchers.retain_mut(|watcher| {
            let seen = match watcher.position {
                true => now.clone(),
                false => now.clone().map(|current| Current {
                    position: 0,
                    ..current
                }),
            };
            if watcher.told.as_ref() == Some(&seen) {
                return !watcher.sink.is_closed();
            }
            watcher.told = Some(seen);
            watcher
                .sink
                .send(Reply::Value(Value::Current(now.clone().map(Box::new))))
                .is_ok()
        });
        if self.watchers.is_empty() {
            self.watching = None;
        }
    }

    /// Carries out `request` and sends what to answer it into `reply`, at once or, for a
    /// command that fetches, once it is done.
    pub fn answer(
        &mut self,
        request: Request,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let answer = match request {
            Request::Playback(command) => self
                .playback
                .update(cx, |playback, cx| play(playback, command, cx)),
            Request::Queue(command) => return self.queue(command, reply, cx),
            Request::Playlists(command) => return self.playlists(command, reply, cx),
            Request::Provider(command) => return self.provider(command, reply, cx),
            Request::Output(command) => return self.output(command, reply, cx),
            Request::Home => Reply::Value(Value::Home(self.home(cx))),
            Request::Search(query) => return self.search(query, reply, cx),
            Request::Session(command) => session(command, cx),
            Request::Lyrics => return lyrics(self.playback.read(cx), reply, cx),
            Request::Like(switch) => return self.like(switch, reply, cx),
            // a watch is answered as a stream, by `watch`, and never reaches here
            Request::Watch(_) => Reply::Failed(Failure::Malformed),
        };
        reply.send(answer).ok();
    }

    /// Reads or changes the favorite state of the track shown by the active playback device.
    fn like(
        &mut self,
        switch: Option<Switch>,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let Some(track) = self.playback.read(cx).shown_track(cx) else {
            reply.send(Reply::Failed(Failure::NoCurrentTrack)).ok();
            return;
        };
        let Some(id) = track.id.as_ref() else {
            reply.send(Reply::Failed(Failure::MissingTrackId)).ok();
            return;
        };
        let shelf = Shelf::of_track(id);
        if self.session.read(cx).client_of(shelf).is_none() {
            reply.send(Reply::Failed(Failure::Unsupported)).ok();
            return;
        }
        let saved = {
            let library = self.library.read(cx);
            if library.loading(shelf, LibraryPart::Tracks) || library.pending(id) {
                reply.send(Reply::Failed(Failure::Busy)).ok();
                return;
            }
            library.saved(id)
        };
        let Some(switch) = switch else {
            reply.send(Reply::Value(Value::Liked(saved))).ok();
            return;
        };
        let wanted = favorite_target(saved, switch);
        if wanted == saved {
            reply.send(Reply::Done).ok();
            return;
        }
        let completed = self
            .library
            .update(cx, |library, cx| library.save_track(track, wanted, cx));
        self.answer_once(completed, Failure::FavoriteUpdateFailed, reply, cx);
    }

    /// Answers a change once `completed` tells how it ended, with `refusal` when it did not go
    /// through.
    fn answer_once(
        &mut self,
        completed: oneshot::Receiver<bool>,
        refusal: Failure,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let key = self.issued;
        self.issued += 1;
        let task = cx.spawn(async move |this, cx| {
            let answer = match completed.await {
                Ok(true) => Reply::Done,
                Ok(false) => Reply::Failed(refusal),
                Err(_) => {
                    log::warn!("control: a change ended before it completed: {refusal:?}");
                    Reply::Failed(refusal)
                }
            };
            this.update(cx, |this, _| {
                reply.send(answer).ok();
                this.pending.remove(&key);
            })
            .ok();
        });
        self.pending.insert(key, task);
    }

    /// Queues the items of `command`, or the best hit of the search it carries, which first has
    /// to be found.
    fn queue(
        &mut self,
        command: QueueCommand,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let (items, placement) = match command {
            QueueCommand::Snapshot => {
                let snapshot = queue_snapshot(self.playback.read(cx), cx);
                reply.send(Reply::Value(Value::Queue(snapshot))).ok();
                return;
            }
            QueueCommand::Add(items) => (items, Place::Queue(QueuePlacement::End)),
            QueueCommand::PlayNext(items) => (items, Place::Queue(QueuePlacement::Next)),
            QueueCommand::At { items, position } => {
                let Some(placement) = Self::placement_for(position) else {
                    reply.send(Reply::Failed(Failure::Malformed)).ok();
                    return;
                };
                // A steered device only accepts an append. Refuse before fetching anything so
                // no track lands at the end of a queue the listener never asked us to change.
                let steered = self.playback.read(cx).steered(cx).is_some();
                if steered {
                    reply.send(Reply::Failed(Failure::SteeredReadOnly)).ok();
                    return;
                }
                (items, Place::Queue(placement))
            }
            QueueCommand::Play(items) => (items, Place::Now),
            edit @ (QueueCommand::Remove { .. }
            | QueueCommand::Move { .. }
            | QueueCommand::ClearUpcoming) => {
                reply.send(self.edit_queue(edit, cx)).ok();
                return;
            }
        };
        if let [Item::Local { text, kind }] = items.as_slice() {
            let (text, kind) = (text.clone(), *kind);
            return self.local(text, kind, placement, reply, cx);
        }
        if !items.iter().any(|item| matches!(item, Item::Search { .. })) {
            return self.enqueue(items, placement, reply, cx);
        }
        // a search is queued alone, as the command line holds it to
        let Ok([Item::Search { text, kind }]) = <[Item; 1]>::try_from(items) else {
            reply.send(Reply::Failed(Failure::Malformed)).ok();
            return;
        };
        let query = SearchQuery {
            text: text.clone(),
            kind: Some(kind),
            limit: 1,
        };
        self.find(query, cx, move |this, found, cx| {
            let failure = match found.map(|hits| hits.into_iter().next()) {
                Ok(Some(hit)) => {
                    return this.enqueue(vec![Item::Link(hit.link)], placement, reply, cx);
                }
                Ok(None) => Failure::NothingFound(text),
                Err(failure) => failure,
            };
            reply.send(Reply::Failed(failure)).ok();
        });
    }

    /// Lists or changes the listener's playlists. A change answers once Sonora has accepted it;
    /// the app posts its own result when the provider finishes, as it does for edits in the UI.
    fn playlists(
        &mut self,
        command: PlaylistCommand,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let command = match command {
            PlaylistCommand::List => {
                self.listing.push(reply);
                return self.list_playlists(cx);
            }
            PlaylistCommand::Tracks { id } => return self.playlist_tracks(id, reply, cx),
            PlaylistCommand::Play { id } => {
                let shelf = Shelf::of(&ItemId::read(id.as_str()));
                let client = self.session.read(cx).client_of(shelf);
                let source = Source::Link(id.clone(), Linked::Playlist(id));
                return self.fetch_into(vec![source], client, shelf, Place::Now, reply, cx);
            }
            command => command,
        };

        // The playlist a command names arrives as text from the command line and is read here.
        let (shelf, item) = match &command {
            PlaylistCommand::Create { local, .. } => (
                match local {
                    true => Shelf::Local,
                    false => Shelf::Streaming,
                },
                None,
            ),
            PlaylistCommand::Rename { id, .. }
            | PlaylistCommand::Visibility { id, .. }
            | PlaylistCommand::Delete { id } => {
                let item = ItemId::read(id.as_str());
                (Shelf::of(&item), Some(item))
            }
            PlaylistCommand::AddTracks { id, tracks }
            | PlaylistCommand::RemoveTracks { id, tracks } => {
                if tracks.is_empty() {
                    reply.send(Reply::Failed(Failure::Malformed)).ok();
                    return;
                }
                let item = ItemId::read(id.as_str());
                if self
                    .library
                    .read(cx)
                    .playlist(&item)
                    .is_some_and(|playlist| !playlist.takes_tracks())
                {
                    reply.send(Reply::Failed(Failure::ReadOnlyPlaylist)).ok();
                    return;
                }
                (Shelf::of(&item), Some(item))
            }
            PlaylistCommand::List
            | PlaylistCommand::Tracks { .. }
            | PlaylistCommand::Play { .. } => unreachable!(),
        };

        if let PlaylistCommand::Create { tracks, .. } | PlaylistCommand::AddTracks { tracks, .. } =
            &command
            && let Some(foreign) = tracks.iter().find(|id| {
                let track = TrackId::from(*id);
                track.is_station() || Shelf::of_track(&track) != shelf
            })
        {
            let failure = Failure::ForeignTrack(foreign.clone());
            reply.send(Reply::Failed(failure)).ok();
            return;
        }

        // These are the same conditions the library refuses a change under, so the reply says
        // busy rather than claiming an edit that never started.
        let blocked = {
            let library = self.library.read(cx);
            library.playlist_busy() || item.as_ref().is_some_and(|id| library.reordering(id))
        };
        let client = self.session.read(cx).client_of(shelf);
        let answer = if blocked {
            Reply::Failed(Failure::Busy)
        } else if let Some(client) = client {
            match (command, item) {
                // The library counts one row per copy of a track, so read the playlist to keep
                // the count and Undo right when the same id appears more than once.
                (PlaylistCommand::RemoveTracks { id, tracks }, Some(item)) => {
                    let epoch = self.library.read(cx).shelf_epoch(shelf);
                    let fetch_id = id.clone();
                    // `playlist_tracks` walks every page; `playlist` only returns the first one
                    // on providers that paginate, which would leave later copies behind.
                    let fetch = Io::global(cx)
                        .spawn(async move { client.playlist_tracks(&fetch_id).await });
                    let key = self.issued;
                    self.issued += 1;
                    let task = cx.spawn(async move |this, cx| {
                        let fetched = join(fetch).await;
                        this.update(cx, |this, cx| {
                            let wanted: HashSet<TrackId> =
                                tracks.iter().map(TrackId::from).collect();
                            let rows = match fetched {
                                Ok(tracks) => Some(
                                    tracks
                                        .into_iter()
                                        .filter_map(|track| track.id)
                                        .filter(|track_id| wanted.contains(track_id))
                                        .collect::<Vec<_>>(),
                                ),
                                Err(error) => {
                                    log::warn!(
                                        "control: cannot read a playlist before removing tracks: {error:#}"
                                    );
                                    None
                                }
                            };
                            // The provider that answered the fetch may not be the one on duty
                            // now, and the library writes with the account active at write time.
                            let changed_account =
                                this.library.read(cx).shelf_epoch(shelf) != epoch;
                            // Without the exact rows the library would miscount repeated tracks
                            // and undo only one copy, so refuse the edit instead.
                            let answer = if changed_account {
                                Reply::Failed(Failure::AccountChanged)
                            } else {
                                match rows {
                                    Some(rows) if rows.is_empty() => {
                                        Reply::Failed(Failure::NothingFound(tracks.join(" ")))
                                    }
                                    Some(rows) => {
                                        let started = this.library.update(cx, |library, cx| {
                                            library
                                                .remove_tracks_from_playlist(item.clone(), rows, cx)
                                        });
                                        match started {
                                            true => Reply::Done,
                                            false => Reply::Failed(Failure::Busy),
                                        }
                                    }
                                    None => Reply::Failed(Failure::Unfetched(id)),
                                }
                            };
                            reply.send(answer).ok();
                            this.pending.remove(&key);
                        })
                        .ok();
                    });
                    self.pending.insert(key, task);
                    return;
                }
                change => {
                    let changed = self.library.update(cx, |library, cx| match change {
                        (PlaylistCommand::Create { name, tracks, .. }, _) => library
                            .create_playlist(name, Addition::Tracks(typed(tracks)), shelf, cx),
                        (PlaylistCommand::Rename { name, .. }, Some(id)) => {
                            library.rename_playlist(id, name, cx)
                        }
                        (PlaylistCommand::Visibility { public, .. }, Some(id)) => {
                            library.set_playlist_public(id, public, cx)
                        }
                        (PlaylistCommand::AddTracks { tracks, .. }, Some(id)) => {
                            library.add_tracks_to_playlist(id, Addition::Tracks(typed(tracks)), cx)
                        }
                        (PlaylistCommand::Delete { .. }, Some(id)) => {
                            library.delete_playlist(id, cx)
                        }
                        _ => unreachable!(),
                    });
                    return self.answer_once(changed, Failure::PlaylistUpdateFailed, reply, cx);
                }
            }
        } else {
            Reply::Failed(Failure::SignedOut)
        };
        reply.send(answer).ok();
    }

    /// Answers every waiting `sonora playlist list`. Right after a start nothing is there to list
    /// until the account has signed in and its playlists arrive, so they wait for that.
    fn list_playlists(&mut self, cx: &mut Context<Self>) {
        if self.listing.is_empty() {
            return;
        }
        let library = self.library.read(cx);
        let streaming = library.state(Shelf::Streaming).playlists();
        let session = self.session.read(cx);
        // with no client, as when the account cannot be reached, nothing is on its way
        let arriving = session.is_pending()
            || (session.client().is_some()
                && library.waiting(Shelf::Streaming, LibraryPart::Playlists, cx));
        if streaming.is_empty() && arriving {
            return;
        }
        let items: Vec<_> = streaming
            .iter()
            .chain(library.state(Shelf::Local).playlists())
            .map(|playlist| wire::PlaylistSummary {
                id: playlist.id.to_string(),
                name: playlist.name.clone(),
                public: playlist.public,
                owned: playlist.owned,
                editable: playlist.takes_tracks(),
            })
            .collect();
        for reply in self.listing.drain(..) {
            reply
                .send(Reply::Value(Value::Playlists(items.clone())))
                .ok();
        }
    }

    /// Answers with every track of a playlist. The page Sonora keeps of it answers at once while
    /// it matches the library, and the provider lists it otherwise. Tracks whose removal still
    /// waits for its toast are left out, as the playlist's page leaves them out.
    fn playlist_tracks(
        &mut self,
        id: String,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let item = ItemId::read(id.as_str());
        let shelf = Shelf::of(&item);
        let session = self.session.read(cx);
        let (Some(catalog), Some(client)) = (session.catalog(shelf), session.client_of(shelf))
        else {
            reply.send(Reply::Failed(Failure::SignedOut)).ok();
            return;
        };
        let library = self.library.read(cx);
        let row = library.playlist(&item).cloned();
        let contents = library.contents(&item).cloned();
        let withheld = library.withheld(&item);
        let read = Io::global(cx).spawn(async move {
            let kept = match &row {
                Some(row) if catalog.kept_matches(row).await => {
                    catalog.kept_playlist(&item).await.filter(|kept| {
                        contents.is_none_or(|contents| {
                            let listed = kept.tracks.iter().filter_map(|track| track.id.as_ref());
                            contents == listed.cloned().collect()
                        })
                    })
                }
                _ => None,
            };
            let detail = match kept {
                Some(kept) => kept,
                None => catalog.whole_playlist(&item).await?,
            };
            let tracks = detail
                .tracks
                .iter()
                .filter(|track| track.id.as_ref().is_none_or(|id| !withheld.contains(id)))
                .map(|track| wire_track(track, Some(client.as_ref())))
                .collect();
            anyhow::Ok(tracks)
        });
        let key = self.issued;
        self.issued += 1;
        let task = cx.spawn(async move |this, cx| {
            let read = join(read).await;
            this.update(cx, |this, cx| {
                let answer = match read {
                    Ok(tracks) => Reply::Value(Value::Tracks(tracks)),
                    Err(error) => {
                        log::warn!("control: cannot list a playlist: {error:#}");
                        noted(&error, cx);
                        Reply::Failed(Failure::Unfetched(id))
                    }
                };
                reply.send(answer).ok();
                this.pending.remove(&key);
            })
            .ok();
        });
        self.pending.insert(key, task);
    }

    /// Lists the output devices, tells the chosen one or moves playback onto another. The
    /// devices are read again first, since one plugged in lately is only found by asking. A
    /// move answers once the device has opened, or would not.
    fn output(
        &mut self,
        command: OutputCommand,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let outputs = Sonora::global(cx).outputs.clone();
        let read = outputs.update(cx, |outputs, cx| outputs.refresh(cx));
        let key = self.issued;
        self.issued += 1;
        let task = cx.spawn(async move |this, cx| {
            read.await.ok();
            this.update(cx, |this, cx| {
                this.pending.remove(&key);
                let held = outputs.read(cx);
                let chosen = held.chosen();
                let listed = held.devices().iter().map(|device| wire::Output {
                    id: device.id.clone(),
                    name: device.name.clone(),
                    detail: device.detail.clone(),
                    current: chosen == Some(device.id.as_str()),
                    system: device.system,
                    direct: device.direct,
                });
                let choice = match command {
                    OutputCommand::List => {
                        let value = Value::Outputs(listed.collect());
                        reply.send(Reply::Value(value)).ok();
                        return;
                    }
                    OutputCommand::Current => {
                        let value = Value::Output(listed.into_iter().find(|output| output.current));
                        reply.send(Reply::Value(value)).ok();
                        return;
                    }
                    OutputCommand::Choose(choice) => choice,
                };
                let (id, name) = match choice {
                    OutputChoice::System => (None, "the system default".to_owned()),
                    OutputChoice::Device(wanted) => {
                        let devices: Vec<_> = listed.collect();
                        let found = devices
                            .iter()
                            .find(|output| output.id == wanted)
                            .or_else(|| devices.iter().find(|output| output.name == wanted));
                        let Some(found) = found else {
                            let failure = Failure::UnknownOutput(wanted);
                            reply.send(Reply::Failed(failure)).ok();
                            return;
                        };
                        (Some(found.id.clone()), found.name.clone())
                    }
                };
                if held.switching() {
                    reply.send(Reply::Failed(Failure::Busy)).ok();
                    return;
                }
                let moved = outputs.update(cx, |outputs, cx| outputs.choose(id, cx));
                this.answer_once(moved, Failure::OutputFailed(name), reply, cx);
            })
            .ok();
        });
        self.pending.insert(key, task);
    }

    /// Applies a remove, move or clear to the queue on show and says how it went. Only another Sonora app lets
    /// its queue be changed from here, so an edit is refused while any other device has playback.
    fn edit_queue(&mut self, edit: QueueCommand, cx: &mut Context<Self>) -> Reply {
        if !self.playback.read(cx).shown_queue(cx).editable() {
            return Reply::Failed(Failure::SteeredReadOnly);
        }
        self.playback.update(cx, |playback, cx| {
            let (done, uid) = match edit {
                QueueCommand::Remove { uid } => (playback.remove_queued(&uid, cx), uid),
                QueueCommand::Move { uid, gap } => (playback.move_queued(&uid, gap, cx), uid),
                QueueCommand::ClearUpcoming => {
                    playback.clear_queued(cx);
                    return Reply::Done;
                }
                _ => return Reply::Failed(Failure::Unsupported),
            };
            match done {
                true => Reply::Done,
                false => Reply::Failed(Failure::UnknownQueueEntry(uid)),
            }
        })
    }

    /// Where a 1-based queue position puts its items. Position 1 is the `Next` placement, the same
    /// as `play-next`, and a later one is a gap the queue caps ahead of the suggested tracks.
    fn placement_for(position: usize) -> Option<QueuePlacement> {
        match position.checked_sub(1) {
            None => None,
            Some(0) => Some(QueuePlacement::Next),
            Some(gap) => Some(QueuePlacement::Gap(gap)),
        }
    }

    /// Plays or queues the best match of `text` and `kind` in the local library, ranked as the
    /// search page ranks it. With nothing found, nothing is fetched or played.
    fn local(
        &mut self,
        text: String,
        kind: Kind,
        placement: Place,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let sources: Vec<Source> = {
            let library = self.library.read(cx).state(Shelf::Local);
            search::matching(
                library.tracks(),
                library.albums(),
                library.playlists(),
                &text,
                search_kind(kind),
                1,
            )
            .into_iter()
            .filter_map(local_source)
            .collect()
        };
        if sources.is_empty() {
            reply.send(Reply::Failed(Failure::NothingFound(text))).ok();
            return;
        }
        let client = self.session.read(cx).local_client();
        self.fetch_into(sources, client, Shelf::Local, placement, reply, cx);
    }

    /// Fetches every item at once and queues them together, in the order they were given. One
    /// that fails refuses the whole command, so nothing is queued half.
    fn enqueue(
        &mut self,
        items: Vec<Item>,
        placement: Place,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let sources = items
            .into_iter()
            .map(|item| self.source(item, cx))
            .collect::<Result<Vec<_>, _>>();
        let sources = match sources {
            Ok(sources) => sources,
            Err(failure) => {
                reply.send(Reply::Failed(failure)).ok();
                return;
            }
        };
        let client = self.session.read(cx).client();
        self.fetch_into(sources, client, Shelf::Streaming, placement, reply, cx);
    }

    /// Fetches what `sources` stand for, links through `client` of `shelf`, then places the
    /// tracks together and answers. One that fails refuses the whole command, so nothing is
    /// queued half.
    fn fetch_into(
        &mut self,
        sources: Vec<Source>,
        client: Option<Arc<dyn MusicApi>>,
        shelf: Shelf,
        placement: Place,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let local = session.local_provider();
        let features = session.features_of(shelf).clone();
        let fetch = Io::global(cx).spawn(async move {
            let fetches = sources
                .into_iter()
                .map(|source| fetch(source, &local, client.as_ref(), &features, shelf));
            anyhow::Ok(future::try_join_all(fetches).await)
        });
        let key = self.issued;
        self.issued += 1;
        let task = cx.spawn(async move |this, cx| {
            let fetched = join(fetch).await;
            this.update(cx, |this, cx| {
                let answer = match fetched {
                    Ok(Ok(batches)) => {
                        this.place(batches, placement, cx);
                        Reply::Done
                    }
                    Ok(Err(missed)) => {
                        if let Some(error) = &missed.error {
                            noted(error, cx);
                        }
                        Reply::Failed(missed.failure)
                    }
                    Err(error) => {
                        log::warn!("control: cannot queue: {error:#}");
                        Reply::Failed(Failure::Malformed)
                    }
                };
                reply.send(answer).ok();
                this.pending.remove(&key);
            })
            .ok();
        });
        self.pending.insert(key, task);
    }

    /// Searches the current provider and answers with the hits.
    fn search(
        &mut self,
        query: SearchQuery,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        self.find(query, cx, move |_, found, _| {
            let answer = match found {
                Ok(hits) => Reply::Value(Value::Hits(hits)),
                Err(failure) => Reply::Failed(failure),
            };
            reply.send(answer).ok();
        });
    }

    /// Searches the current provider the way the search page does, ranked against the library
    /// alike, and hands `then` the hits that have a link to act on.
    fn find(
        &mut self,
        query: SearchQuery,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<Vec<wire::Hit>, Failure>, &mut Context<Self>) + 'static,
    ) {
        let Some(client) = self.session.read(cx).client() else {
            return then(self, Err(Failure::SignedOut), cx);
        };
        let fetch = {
            let client = client.clone();
            let asked = query.text.clone();
            Io::global(cx).spawn(async move { anyhow::Ok(client.search_all(&asked).await) })
        };
        let key = self.issued;
        self.issued += 1;
        let task = cx.spawn(async move |this, cx| {
            let fetched = join(fetch).await;
            this.update(cx, |this, cx| {
                this.pending.remove(&key);
                let found = match fetched {
                    Ok(found) => this.hits(&query, found, client.as_ref(), cx),
                    Err(error) => {
                        log::warn!("control: cannot search: {error:#}");
                        Err(Failure::Unfetched(query.text.clone()))
                    }
                };
                then(this, found, cx);
            })
            .ok();
        });
        self.pending.insert(key, task);
    }

    /// Ranks what the provider found against the library and keeps `query.limit` hits of the
    /// kind asked for. A part of the search that failed is left out, as the search page leaves
    /// it, and only a search that failed whole is refused.
    fn hits(
        &self,
        query: &SearchQuery,
        found: Found,
        client: &dyn MusicApi,
        cx: &mut App,
    ) -> Result<Vec<wire::Hit>, Failure> {
        if found.is_failed()
            && let Err(error) = &found.tracks
        {
            log::warn!("control: cannot search: {error:#}");
            noted(error, cx);
            return Err(Failure::Unfetched(query.text.clone()));
        }
        let Found {
            tracks,
            albums,
            playlists,
            artists,
            mixed,
        } = found;
        // a kind that failed has no place in the provider's order, so the rest is ranked by text
        let whole = tracks.is_ok() && albums.is_ok() && playlists.is_ok() && artists.is_ok();
        let catalog = Catalog {
            tracks: tracks.unwrap_or_default(),
            albums: albums.unwrap_or_default(),
            playlists: playlists.unwrap_or_default(),
            artists: artists.unwrap_or_default(),
            mixed: mixed.filter(|_| whole),
        };
        let library = self.library.read(cx).state(Shelf::Streaming);
        let ranked = search::rank(
            &[library.tracks()],
            &[library.albums()],
            &[library.playlists()],
            &[],
            &catalog,
            &HashMap::new(),
            &query.text,
        );
        Ok(ranked
            .into_iter()
            .filter_map(|hit| wire_hit(hit, client))
            .filter(|hit| query.kind.is_none_or(|kind| hit.kind == kind))
            .take(query.limit.into())
            .collect())
    }

    /// Lists the providers or tells the current one at once. A switch answers once the session
    /// has signed in, or failed to, so a script can go on to use the provider it asked for.
    fn provider(
        &mut self,
        command: ProviderCommand,
        reply: oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let value = match command {
            ProviderCommand::List => Value::Providers(
                session
                    .providers()
                    .filter(|info| !info.spare)
                    .map(|info| wire::Provider {
                        slug: info.slug.to_owned(),
                        stored: info.stored,
                        current: info.active,
                    })
                    .collect(),
            ),
            ProviderCommand::Current(None) => {
                Value::Provider(session.provider_slug().map(str::to_owned))
            }
            ProviderCommand::Current(Some(slug)) => return self.switch(slug, reply, cx),
        };
        reply.send(Reply::Value(value)).ok();
    }

    fn switch(&mut self, slug: String, reply: oneshot::Sender<Reply>, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let refusal = match session.account(&slug) {
            None => Some(Failure::UnknownProvider(slug.clone())),
            Some((name, false)) => Some(Failure::NoAccount(name.to_owned())),
            Some(_) if self.switching.is_some() || session.is_pending() => Some(Failure::Busy),
            Some(_) => None,
        };
        if let Some(failure) = refusal {
            reply.send(Reply::Failed(failure)).ok();
            return;
        }
        if settled_on(session, &slug) {
            reply.send(Reply::Done).ok();
            return;
        }
        let name = session.account(&slug).map_or("", |(name, _)| name);
        self.switching = Some(Switching {
            slug: slug.clone(),
            name,
            reply,
        });
        self.session
            .update(cx, |session, cx| session.switch(&slug, cx));
    }

    /// Answers a waiting switch once the session is no longer signing in. A provider that could
    /// not sign in hands over to another, so landing elsewhere is a failure.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if session.is_pending() {
            return;
        }
        let Some(switching) = self.switching.take() else {
            return;
        };
        let answer = match settled_on(session, &switching.slug) {
            true => Reply::Done,
            false => Reply::Failed(Failure::SignInFailed(switching.name.to_owned())),
        };
        switching.reply.send(answer).ok();
    }

    /// Checks an item before anything is fetched: a link has to be a track, album, playlist or
    /// artist of the provider signed in now.
    fn source(&self, item: Item, cx: &App) -> Result<Source, Failure> {
        let link = match item {
            Item::Path(path) => return Ok(Source::Path(path)),
            Item::Link(link) => link,
            // `queue` finds a search or local matches before anything reaches here
            Item::Search { .. } | Item::Local { .. } => return Err(Failure::Malformed),
        };
        let session = self.session.read(cx);
        let Some((slug, linked)) = session.read_link(&link) else {
            return Err(Failure::Unqueueable(link));
        };
        let current = session.provider_slug().ok_or(Failure::SignedOut)?;
        if slug != current {
            let name = |slug: &'static str| session.account(slug).map_or(slug, |(name, _)| name);
            return Err(Failure::OtherProvider {
                link: name(slug).to_owned(),
                current: name(current).to_owned(),
            });
        }
        if session.client().is_none() {
            return Err(Failure::SignedOut);
        }
        match linked {
            // whether an account puts out music is only known once it is read
            Linked::Track(_)
            | Linked::Album(_)
            | Linked::Playlist(_)
            | Linked::Artist(_)
            | Linked::User(_) => Ok(Source::Link(link, linked)),
            // A station has no list to queue: it is picked as it plays.
            Linked::Station(_) | Linked::Jam(_) | Linked::Short => Err(Failure::Unqueueable(link)),
        }
    }

    /// Plays or queues what was fetched in one go, so the items keep their order and one toast
    /// tells of them. A lone collection keeps its origin, several mixed ones have none.
    fn place(&self, batches: Vec<Batch>, placement: Place, cx: &mut App) {
        let (tracks, origin) = match <[Batch; 1]>::try_from(batches) {
            Ok([batch]) => (batch.tracks, batch.origin),
            Err(batches) => (
                batches.into_iter().flat_map(|batch| batch.tracks).collect(),
                None,
            ),
        };
        if tracks.is_empty() {
            return;
        }
        // with nothing playing the tracks start by themselves, so only a queue that already
        // plays is skipped forward into them
        let playing = self.playback.read(cx).steered(cx).is_some()
            || Sonora::global(cx).queue.read(cx).current().is_some();
        self.playback.update(cx, |playback, cx| match placement {
            Place::Now => {
                playback.insert_all(tracks, 0, origin, cx);
                if playing {
                    playback.next(cx);
                }
            }
            Place::Queue(placement) => playback.enqueue_tracks(tracks, origin, placement, cx),
        });
    }
}

/// Resolves an explicit or relative favorite command to the state it asks for.
fn favorite_target(saved: bool, switch: Switch) -> bool {
    match switch {
        Switch::On => true,
        Switch::Off => false,
        Switch::Toggle => !saved,
    }
}

/// Starts, joins or leaves a Sonora Session, or says which one Sonora is in. A start or join
/// answers before the server does, so `sonora session` tells whether it went through.
fn session(command: SessionCommand, cx: &mut App) -> Reply {
    let listening = Sonora::global(cx).listening.clone();
    match command {
        SessionCommand::Status => {
            let listening = listening.read(cx);
            let info = listening.room().map(|room| SessionInfo {
                code: room.code.clone(),
                provider: room.provider.clone(),
                hosting: room.hosting(),
                members: room
                    .host()
                    .into_iter()
                    .chain(room.members.iter().filter(|member| !member.host))
                    .map(|member| member.name.clone())
                    .collect(),
            });
            return Reply::Value(Value::Session(info));
        }
        SessionCommand::Start if !listening.read(cx).available(cx) => {
            return Reply::Failed(Failure::SignedOut);
        }
        SessionCommand::Start => listening.update(cx, |listening, cx| listening.start(cx)),
        SessionCommand::Join(Some(code)) => {
            listening.update(cx, |listening, cx| listening.join(&code, cx))
        }
        SessionCommand::Join(None) => {
            listening.update(cx, |listening, cx| listening.show_join(true, cx))
        }
        SessionCommand::Leave => listening.update(cx, |listening, cx| listening.leave(cx)),
    }
    Reply::Done
}

fn play(playback: &mut Playback, command: PlaybackCommand, cx: &mut Context<Playback>) -> Reply {
    match command {
        PlaybackCommand::Play => playback.resume(cx),
        PlaybackCommand::Pause => playback.pause(cx),
        PlaybackCommand::Toggle => playback.toggle_play(cx),
        PlaybackCommand::Next => playback.next(cx),
        PlaybackCommand::Previous => playback.previous(cx),
        PlaybackCommand::Seek(percent) => playback.seek_fraction(f32::from(percent) / 100., cx),
        PlaybackCommand::SeekTime(time) => {
            let target = moment(playback, time, cx);
            playback.seek(target, cx);
        }
        PlaybackCommand::CurrentTrack => {
            return Reply::Value(Value::Current(current(playback, cx).map(Box::new)));
        }
        PlaybackCommand::Volume(None) => {
            return Reply::Value(Value::Volume(percent(playback.shown_volume(cx))));
        }
        PlaybackCommand::Volume(Some(level)) => {
            let target = match level {
                Level::To(level) => i16::from(level),
                Level::By(step) => i16::from(percent(playback.shown_volume(cx))) + i16::from(step),
            };
            playback.set_volume(f32::from(target.clamp(0, 100)) / 100., cx);
        }
        PlaybackCommand::Mute(None) => {
            return Reply::Value(Value::Muted(playback.muted(cx)));
        }
        PlaybackCommand::Mute(Some(switch)) => match switch {
            Switch::On => playback.set_muted(true, cx),
            Switch::Off => playback.set_muted(false, cx),
            Switch::Toggle => playback.toggle_muted(cx),
        },
        PlaybackCommand::Shuffle(None) => {
            return Reply::Value(Value::Shuffle(playback.shown_shuffle(cx)));
        }
        PlaybackCommand::Shuffle(Some(switch)) => match switch {
            Switch::On => playback.set_shuffle(true, cx),
            Switch::Off => playback.set_shuffle(false, cx),
            Switch::Toggle => playback.toggle_shuffle(cx),
        },
        PlaybackCommand::Repeat(None) => {
            return Reply::Value(Value::Repeat(wire_repeat(playback.shown_repeat(cx))));
        }
        PlaybackCommand::Repeat(Some(repeat)) => {
            let repeat = match repeat {
                commands::Repeat::Off => Repeat::Off,
                commands::Repeat::All => Repeat::All,
                commands::Repeat::One => Repeat::One,
            };
            playback.set_repeat(repeat, cx);
        }
    }
    Reply::Done
}

/// The track ids a command names, read from their text.
fn typed(ids: Vec<String>) -> Vec<TrackId> {
    ids.into_iter().map(TrackId::from).collect()
}

/// A retained offline account can still expose local cards, even after the streaming
/// client goes away. Signed-out and other unavailable sessions keep the empty reply.
fn home_snapshot(
    state: &SessionState,
    has_browsing_client: bool,
    picks: &[music::GenreItem],
    sections: &[music::GenreSection],
    share: impl Fn(Shelf, MediaKind, &str) -> Option<String>,
) -> Vec<wire::HomeSection> {
    if !has_browsing_client && !matches!(state, SessionState::Offline(_)) {
        return Vec::new();
    }
    // Bound the work on the main thread even for a provider with very long shelves.
    const SHELVES: usize = 24;
    const CARDS: usize = 24;
    std::iter::once(("home-quick-picks", picks))
        .chain(
            sections
                .iter()
                .map(|section| (section.title.as_str(), section.items.as_slice())),
        )
        .take(SHELVES)
        .filter_map(|(title, cards)| {
            let items = cards
                .iter()
                .take(CARDS)
                .filter_map(|card| home_hit(card, &share))
                .collect();
            home_section(title, items)
        })
        .collect()
}

fn home_section(title: &str, items: Vec<wire::Hit>) -> Option<wire::HomeSection> {
    (!items.is_empty()).then(|| wire::HomeSection {
        title: i18n::translate(title).to_string(),
        items,
    })
}

/// Only cards with a link the queue commands understand belong in the snapshot.
fn home_hit(
    card: &music::GenreItem,
    share: impl FnOnce(Shelf, MediaKind, &str) -> Option<String>,
) -> Option<wire::Hit> {
    use music::GenreItem;
    let (shelf, kind, id, title, by, duration) = match card {
        GenreItem::Genre(_) | GenreItem::Station(_) => return None,
        GenreItem::Track(track) => {
            let id = track.id.as_ref()?;
            (
                Shelf::of_track(id),
                Kind::Song,
                id.to_string(),
                track.name.clone(),
                track.artists.to_string(),
                Some(track.duration.as_secs()),
            )
        }
        GenreItem::Album(album) => (
            Shelf::of(&album.id),
            Kind::Album,
            album.id.to_string(),
            album.name.clone(),
            album.artists.clone(),
            None,
        ),
        GenreItem::Artist(artist) => (
            Shelf::of(&artist.id),
            Kind::Artist,
            artist.id.to_string(),
            artist.name.clone(),
            String::new(),
            None,
        ),
        GenreItem::Playlist(list) => (
            Shelf::of(&list.id),
            Kind::Playlist,
            list.id.to_string(),
            list.name.clone(),
            list.owner.clone(),
            None,
        ),
    };
    linked_hit(kind, id, title, by, duration, |media, id| {
        share(shelf, media, id)
    })
}

/// A search hit as the command line lists it, or `None` for one with no link to act on, as an
/// artist drawn from a track that names no id or a radio station. A provider's station has no
/// list a command could queue.
fn wire_hit(hit: Hit, client: &dyn MusicApi) -> Option<wire::Hit> {
    let (kind, id, title, by, duration) = match hit {
        Hit::Radio(_) | Hit::Station(_) | Hit::Account(_) => return None,
        Hit::Song(track) => (
            Kind::Song,
            track.id?.to_string(),
            track.name,
            track.artists.to_string(),
            Some(track.duration.as_secs()),
        ),
        Hit::Album(album) => (
            Kind::Album,
            album.id.to_string(),
            album.name,
            album.artists,
            None,
        ),
        Hit::Artist(artist) => (
            Kind::Artist,
            artist.id?.to_string(),
            artist.name,
            String::new(),
            None,
        ),
        Hit::Playlist(playlist) => (
            Kind::Playlist,
            playlist.id.to_string(),
            playlist.name,
            playlist.owner,
            None,
        ),
    };
    linked_hit(kind, id, title, by, duration, |media, id| {
        client.share_url(media, id)
    })
}

fn linked_hit(
    kind: Kind,
    id: String,
    title: String,
    by: String,
    duration: Option<u64>,
    share: impl FnOnce(MediaKind, &str) -> Option<String>,
) -> Option<wire::Hit> {
    let media = match kind {
        Kind::Song => MediaKind::Track,
        Kind::Album => MediaKind::Album,
        Kind::Artist => MediaKind::Artist,
        Kind::Playlist => MediaKind::Playlist,
    };
    let link = share(media, &id)?;
    Some(wire::Hit {
        kind,
        id,
        title,
        by,
        duration,
        link,
    })
}

/// Whether the session is on `slug` and usable, offline counting since the account is kept.
fn settled_on(session: &Session, slug: &str) -> bool {
    session.provider_slug() == Some(slug)
        && matches!(
            session.state(),
            SessionState::SignedIn(_) | SessionState::Offline(_)
        )
}

/// Where a seek in time lands: the time asked for, or a step from where the track plays now,
/// held inside the track on the steered device when there is one.
fn moment(playback: &Playback, time: Time, cx: &App) -> Duration {
    let (now, length) = match playback.steered(cx) {
        Some(steered) => (steered.state.live_position(), steered.state.duration),
        None => (
            playback.live_position(),
            playback
                .track()
                .map_or(Duration::ZERO, |track| track.duration),
        ),
    };
    let target = match time {
        Time::To(at) => Duration::from_secs(at),
        Time::By(step) => match step < 0 {
            true => now.saturating_sub(Duration::from_secs(step.unsigned_abs())),
            false => now.saturating_add(Duration::from_secs(step.unsigned_abs())),
        },
    };
    match length.is_zero() {
        true => target,
        false => target.min(length),
    }
}

/// What plays now, on the steered device when there is one, or `None` when nothing is loaded.
fn current(playback: &Playback, cx: &App) -> Option<Current> {
    let track = playback.shown_track(cx)?;
    let (state, position) = match playback.steered(cx) {
        Some(steered) => {
            let state = match steered.state.playing {
                true => State::Playing,
                false => State::Paused,
            };
            (state, steered.state.live_position())
        }
        None => {
            let state = match playback.state() {
                PlaybackState::Playing => State::Playing,
                PlaybackState::Paused => State::Paused,
                PlaybackState::Loading => State::Loading,
                PlaybackState::Idle | PlaybackState::Failed(_) => State::Idle,
            };
            (state, playback.live_position())
        }
    };
    let sonora = Sonora::global(cx);
    let session = sonora.session.read(cx);
    let id = track.id.as_ref();
    let provider = match id.is_some_and(TrackId::is_local) {
        true => Some(LOCAL.to_owned()),
        false => session.provider_slug().map(str::to_owned),
    };
    Some(Current {
        state,
        track: wire_track(&track, session.client().as_deref()),
        position: position.as_secs(),
        volume: percent(playback.shown_volume(cx)),
        shuffle: playback.shown_shuffle(cx),
        repeat: wire_repeat(playback.shown_repeat(cx)),
        provider,
        liked: id.is_some_and(|id| sonora.library.read(cx).saved(id)),
        origin: playback.origin(cx).map(wire_origin),
        audio: audio(playback, cx).map(Box::new),
    })
}

/// What Sonora knows of the sound it plays itself: how the track is encoded and where it goes.
/// `None` while another device plays it.
fn audio(playback: &Playback, cx: &App) -> Option<wire::Audio> {
    if playback.steered(cx).is_some() {
        return None;
    }
    let track = playback.track_signal()?;
    let sonora = Sonora::global(cx);
    let direct = match track {
        Some(track) => track.direct,
        // Soloist reports nothing about a track, and only ever plays the provider's
        None => !playback.local_active() && sonora.soloist.read(cx).plays(cx),
    };
    let encoding = track.and_then(|track| track.encoding);
    Some(wire::Audio {
        codec: encoding.and_then(Encoding::codec).map(str::to_owned),
        sample_rate: track.map(|track| track.rate),
        bit_depth: encoding.and_then(Encoding::depth),
        bitrate: encoding.and_then(Encoding::kbps),
        transcoded: track.and_then(|track| track.converted),
        output_device: sonora.outputs.read(cx).label(direct),
    })
}

/// A read-only snapshot of the queue as `sonora queue` prints it, in play order. It reads
/// only what the queue already holds: on a steered device that is the metadata already read
/// in, whose sections stop at the first track not read in yet, so nothing is fetched from a
/// provider to answer. With nothing queued it is empty in every section.
fn queue_snapshot(playback: &Playback, cx: &App) -> QueueSnapshot {
    let view = playback.shown_queue(cx);
    let client = Sonora::global(cx).session.read(cx).client();
    let entry = |position: QueuePosition| {
        view.track(position, cx).map(|track| QueueEntry {
            track: wire_track(&track, client.as_deref()),
            kind: wire_kind(view.kind(position, cx)),
            uid: playback.queue_uid(position, cx),
        })
    };
    let previous = (0..view.sections.past)
        .filter_map(|at| entry(QueuePosition::Past(at)))
        .collect();
    let current = match view.sections.current {
        true => entry(QueuePosition::Current),
        false => None,
    };
    let upcoming = (0..view.sections.upcoming)
        .filter_map(|at| entry(QueuePosition::Upcoming(at)))
        .collect();
    QueueSnapshot::bounded(previous, current, upcoming)
}

/// Sends the held lyrics at the current playback position, including on a steered device.
/// The snapshot is built in the background because the CLI romanizes every supported script.
fn lyrics(playback: &Playback, reply: oneshot::Sender<Reply>, cx: &App) {
    let sonora = Sonora::global(cx);
    let held = sonora.lyrics.read(cx);
    let at = match playback.steered(cx) {
        Some(steered) => steered.state.live_position(),
        None => playback.live_position(),
    };
    let state = held.state().clone();
    let enabled = sonora.settings.read(cx).lyrics_enabled();
    let hit = held.current().cloned();
    cx.background_executor()
        .spawn(async move {
            let snapshot = lyrics_snapshot(&state, enabled, hit.as_ref(), at);
            reply.send(Reply::Value(Value::Lyrics(snapshot))).ok();
        })
        .detach();
}

/// What `state` and the lyrics on show say at `at` into the track. Lyrics that are not ready
/// carry no lines, whatever `hit` still holds, and a synced text has the line sung at `at` and
/// the one after it.
fn lyrics_snapshot(
    state: &LyricsState,
    enabled: bool,
    hit: Option<&LyricsHit>,
    at: Duration,
) -> wire::LyricsSnapshot {
    let status = match (enabled, state) {
        (false, _) => LyricsStatus::Disabled,
        (true, LyricsState::Idle) => LyricsStatus::Idle,
        (true, LyricsState::Loading) => LyricsStatus::Loading,
        (true, LyricsState::Ready) => LyricsStatus::Ready,
        (true, LyricsState::Instrumental) => LyricsStatus::Instrumental,
        (true, LyricsState::Missing) => LyricsStatus::Missing,
        (true, LyricsState::Failed(_)) => LyricsStatus::Failed,
    };
    let snapshot = wire::LyricsSnapshot::without(status);
    let Some(hit) = hit.filter(|_| status == LyricsStatus::Ready) else {
        return snapshot;
    };
    let snapshot = wire::LyricsSnapshot {
        source: Some(hit.source.to_owned()),
        instrumental: hit.instrumental,
        ..snapshot
    };
    let mut sheet = hit.lyrics.clone();
    Romanizer::new(Scripts::ALL).sheet(&mut sheet);
    match &sheet {
        Sheet::Plain { text, romanized } => {
            let romanized: Vec<&str> = romanized
                .iter()
                .flat_map(|romanized| romanized.text.lines())
                .collect();
            let lines = text
                .lines()
                .enumerate()
                .map(|(at, line)| wire::LyricsLine {
                    start_ms: None,
                    text: line.to_owned(),
                    romanized: romanized.get(at).and_then(|line| romanization(line)),
                })
                .collect();
            snapshot.bounded(false, lines, None)
        }
        Sheet::Synced { lines } => {
            let active = lyrics::active(lines, at);
            let lines = lines
                .iter()
                .map(|line| wire::LyricsLine {
                    start_ms: Some(u64::try_from(line.start.as_millis()).unwrap_or(u64::MAX)),
                    text: line.text.clone(),
                    romanized: line
                        .romanized
                        .as_ref()
                        .and_then(|romanized| romanization(&romanized.text)),
                })
                .collect();
            snapshot.bounded(true, lines, active)
        }
    }
}

/// A romanized line, or `None` when it is blank because the line needs none.
fn romanization(line: &str) -> Option<String> {
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

fn wire_kind(kind: Option<QueueKind>) -> QueueEntryKind {
    match kind {
        Some(QueueKind::Queued) => QueueEntryKind::Queued,
        Some(QueueKind::Suggested) => QueueEntryKind::Suggested,
        Some(QueueKind::Context) | None => QueueEntryKind::Context,
    }
}

fn wire_origin(origin: &Origin) -> wire::Origin {
    let kind = match origin.whence {
        Whence::Album => wire::OriginKind::Album,
        Whence::Playlist => wire::OriginKind::Playlist,
        Whence::Artist => wire::OriginKind::Artist,
        Whence::Radio => wire::OriginKind::Radio,
        Whence::CollectionRadio(RadioSeed::Album) => wire::OriginKind::AlbumRadio,
        Whence::CollectionRadio(RadioSeed::Playlist) => wire::OriginKind::PlaylistRadio,
        Whence::CollectionRadio(RadioSeed::Artist) => wire::OriginKind::ArtistRadio,
        Whence::Station => wire::OriginKind::Station,
        Whence::Saved => wire::OriginKind::Liked,
        Whence::Local => wire::OriginKind::Local,
    };
    wire::Origin {
        kind,
        id: origin.id.to_string(),
        name: origin.name.as_ref().map(ToString::to_string),
    }
}

/// A track as the command line lists it. `client` is the signed-in provider's, which knows the
/// web pages of its tracks.
fn wire_track(track: &Track, client: Option<&dyn MusicApi>) -> wire::Track {
    let artists = match track.artist_refs.is_empty() {
        true => vec![track.artists.to_string()],
        false => track
            .artist_refs
            .iter()
            .map(|artist| artist.name.clone())
            .collect(),
    };
    wire::Track {
        id: track.id.as_ref().map(TrackId::to_string),
        title: track.name.clone(),
        artists,
        album: track.album.to_string(),
        cover: track.cover.as_deref().map(str::to_owned),
        duration: track.duration.as_secs(),
        link: track
            .id
            .as_ref()
            .and_then(TrackId::provider)
            .and_then(|id| client?.share_url(MediaKind::Track, id)),
    }
}

fn wire_repeat(repeat: Repeat) -> commands::Repeat {
    match repeat {
        Repeat::Off => commands::Repeat::Off,
        Repeat::All => commands::Repeat::All,
        Repeat::One => commands::Repeat::One,
    }
}

/// A volume level of 0 to 1 as the whole percent the command line speaks.
fn percent(level: f32) -> u8 {
    (level.clamp(0., 1.) * 100.).round() as u8
}

/// The search kind a command-line kind names.
fn search_kind(kind: Kind) -> search::Kind {
    match kind {
        Kind::Song => search::Kind::Song,
        Kind::Album => search::Kind::Album,
        Kind::Artist => search::Kind::Artist,
        Kind::Playlist => search::Kind::Playlist,
    }
}

/// What a local match plays or queues: a song or a station as it is, an album, artist or
/// playlist fetched from the local provider. An artist without an id has nothing to fetch.
fn local_source(hit: Hit) -> Option<Source> {
    match hit {
        Hit::Song(track) => Some(Source::Track(track)),
        Hit::Album(album) => Some(Source::Link(
            album.name,
            Linked::Album(album.id.to_string()),
        )),
        Hit::Artist(artist) => Some(Source::Link(
            artist.name,
            Linked::Artist(artist.id?.to_string()),
        )),
        Hit::Playlist(playlist) => Some(Source::Link(
            playlist.name,
            Linked::Playlist(playlist.id.to_string()),
        )),
        Hit::Radio(station) => Some(Source::Track(Box::new(station.track()))),
        Hit::Station(_) | Hit::Account(_) => None,
    }
}

/// The tracks a checked item stands for. A file is read by the local provider, a link
/// fetched through `client`, the provider of `shelf` it belongs to.
async fn fetch(
    source: Source,
    local: &Arc<dyn MusicProvider>,
    client: Option<&Arc<dyn MusicApi>>,
    features: &Features,
    shelf: Shelf,
) -> Result<Batch, Missed> {
    let (link, linked) = match source {
        Source::Path(path) => {
            let unreadable = || Missed {
                failure: Failure::Unreadable(path.display().to_string()),
                error: None,
            };
            let provider = local.clone();
            let read = path.clone();
            // reading the tags blocks on the disk, which a tokio worker must not
            let tracks = tokio::task::spawn_blocking(move || {
                let files = provider
                    .files_from_playlist(&read)
                    .or_else(|| provider.files_from_folder(&read))
                    .unwrap_or_else(|| vec![read.clone()]);
                files
                    .iter()
                    .filter_map(|file| {
                        let track = provider.track_from_path(file);
                        if track.is_none() {
                            log::warn!("local: cannot open {}", file.display());
                        }
                        track
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .map_err(|_| unreadable())?;
            if tracks.is_empty() {
                return Err(unreadable());
            }
            return Ok(Batch {
                tracks,
                origin: None,
            });
        }
        Source::Track(track) => {
            return Ok(Batch {
                tracks: vec![*track],
                origin: None,
            });
        }
        Source::Link(link, linked) => (link, linked),
    };
    let Some(client) = client else {
        return Err(Missed {
            failure: Failure::SignedOut,
            error: None,
        });
    };
    let unfetched = |link: String, error: anyhow::Error| {
        log::warn!("control: cannot fetch {link}: {error:#}");
        Missed {
            failure: Failure::Unfetched(link),
            error: Some(error),
        }
    };
    let account = matches!(linked, Linked::User(_));
    let linked = match links::as_music(linked, features).await {
        Ok(linked) => linked,
        Err(error) => return Err(unfetched(link, error)),
    };
    let fetched = match linked {
        Linked::Track(id) => client.track(&id).await.map(|track| Batch {
            tracks: vec![track],
            origin: None,
        }),
        Linked::Album(id) => client.album_tracks(&id).await.map(|tracks| {
            let name = tracks.first().map(|track| track.album.clone());
            let origin = Origin::album(shelf.id(id));
            Batch {
                origin: Some(match name {
                    Some(name) => origin.named(name),
                    None => origin,
                }),
                tracks,
            }
        }),
        Linked::Playlist(id) => client.playlist_tracks(&id).await.map(|tracks| Batch {
            tracks,
            origin: Some(Origin::playlist(shelf.id(id))),
        }),
        Linked::Artist(id) => {
            let (profile, tracks) =
                tokio::join!(client.artist_profile(&id), client.artist_tracks(&id));
            tracks.map(|tracks| {
                let origin = Origin::artist(shelf.id(id.as_str()));
                Batch {
                    tracks,
                    origin: Some(match profile {
                        Ok(profile) => origin.named(profile.name),
                        Err(_) => origin,
                    }),
                }
            })
        }
        Linked::Station(_) | Linked::User(_) | Linked::Jam(_) | Linked::Short => {
            return Err(Missed {
                failure: Failure::Unqueueable(link),
                error: None,
            });
        }
    };
    match fetched {
        // the artist page of an account that never put out music
        Ok(batch) if account && batch.tracks.is_empty() => Err(Missed {
            failure: Failure::Unqueueable(link),
            error: None,
        }),
        Ok(batch) => Ok(batch),
        Err(error) => Err(unfetched(link, error)),
    }
}

#[cfg(test)]
mod tests {
    use music::{LyricsLine, RomanizedText};

    use super::*;

    #[test]
    fn home_snapshot_translates_shelf_keys_and_keeps_provider_titles() {
        let item = wire::Hit {
            kind: Kind::Playlist,
            id: "fixture".into(),
            title: "Fixture".into(),
            by: String::new(),
            duration: None,
            link: "https://example.com/playlist/fixture".into(),
        };
        assert_eq!(
            home_section("home-newest-releases", vec![item.clone()])
                .unwrap()
                .title,
            "Newest releases",
        );
        assert_eq!(
            home_section("home-quick-picks", vec![item.clone()])
                .unwrap()
                .title,
            "Quick picks",
        );
        let literal = "Mezclas para viajar";
        assert_eq!(home_section(literal, vec![item]).unwrap().title, literal);
    }

    #[test]
    fn home_links_use_the_shelf_that_owns_each_card() {
        use music::{Album, GenreItem};

        let local_id = TrackId::Local(PathBuf::from("/music/fixture.flac"));
        let local_track = GenreItem::Track(Track {
            id: Some(local_id.clone()),
            ..Track::default()
        });
        let local_album_id = ItemId::local("fixture-album");
        let local_album = GenreItem::Album(Album {
            id: local_album_id.clone(),
            ..Album::default()
        });
        let provider_track = GenreItem::Track(Track {
            id: Some(TrackId::Provider("provider-track".into())),
            ..Track::default()
        });
        let share = |shelf, media, id: &str| match (shelf, media) {
            (Shelf::Local, MediaKind::Track) => {
                assert_eq!(id, local_id.to_string());
                Some("file:///music/fixture.flac".into())
            }
            (Shelf::Local, MediaKind::Album) => {
                assert_eq!(id, local_album_id.as_str());
                Some("file:///music".into())
            }
            (Shelf::Streaming, MediaKind::Track) => Some(format!("https://example.com/track/{id}")),
            _ => None,
        };

        assert_eq!(
            home_hit(&local_track, share).unwrap().link,
            "file:///music/fixture.flac"
        );
        assert_eq!(home_hit(&local_album, share).unwrap().link, "file:///music");
        assert_eq!(
            home_hit(&provider_track, share).unwrap().link,
            "https://example.com/track/provider-track"
        );
        assert!(
            home_hit(&local_track, |shelf, media, id| {
                (shelf == Shelf::Streaming)
                    .then(|| share(shelf, media, id))
                    .flatten()
            })
            .is_none()
        );
    }

    #[test]
    fn offline_home_keeps_local_cards_but_not_unavailable_streaming_cards() {
        use music::{GenreItem, GenreSection, UserProfile};

        let local = GenreItem::Track(Track {
            id: Some(TrackId::Local(PathBuf::from("/music/local.flac"))),
            name: "Local".into(),
            ..Track::default()
        });
        let streaming = GenreItem::Track(Track {
            id: Some(TrackId::Provider("streaming".into())),
            name: "Streaming".into(),
            ..Track::default()
        });
        let picks = [streaming.clone(), local.clone()];
        let sections = [
            GenreSection {
                title: "Mixed shelf".into(),
                items: vec![local, streaming.clone()],
                ..GenreSection::default()
            },
            GenreSection {
                title: "Streaming shelf".into(),
                items: vec![streaming],
                ..GenreSection::default()
            },
        ];
        let offline_share = |shelf, _, _: &str| {
            (shelf == Shelf::Local).then(|| "file:///music/local.flac".to_owned())
        };
        let offline = SessionState::Offline(logic::session::offline_mode());
        let snapshot = home_snapshot(&offline, false, &picks, &sections, offline_share);
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].title, "Quick picks");
        assert_eq!(snapshot[1].title, "Mixed shelf");
        for section in &snapshot {
            assert_eq!(section.items.len(), 1);
            assert_eq!(section.items[0].title, "Local");
            assert_eq!(section.items[0].link, "file:///music/local.flac");
        }
        assert!(home_snapshot(&offline, false, &picks, &sections, |_, _, _| None).is_empty());

        // Local-only has a live browsing client and keeps the same behavior.
        let signed_in = SessionState::SignedIn(UserProfile::default());
        assert_eq!(
            home_snapshot(&signed_in, true, &picks, &sections, offline_share),
            snapshot
        );

        // Stale shelves must not become visible when the session has signed out or is
        // otherwise unavailable. In particular these cases must not request any links.
        for state in [
            SessionState::SignedOut,
            SessionState::Restoring,
            SessionState::Authorizing(None),
            SessionState::Failed(logic::session::offline_mode()),
            signed_in,
        ] {
            assert!(
                home_snapshot(&state, false, &picks, &sections, |_, _, _| {
                    panic!("unavailable session must not read links")
                })
                .is_empty()
            );
        }
    }

    #[test]
    fn queue_position_one_uses_the_next_placement() {
        assert_eq!(Control::placement_for(1), Some(QueuePlacement::Next));
        assert_eq!(Control::placement_for(2), Some(QueuePlacement::Gap(1)));
        assert_eq!(Control::placement_for(0), None);
    }

    fn hit(lyrics: Sheet) -> LyricsHit {
        LyricsHit {
            source: "test",
            lyrics,
            ..Default::default()
        }
    }

    fn synced(starts: &[u64]) -> LyricsHit {
        hit(Sheet::Synced {
            lines: starts
                .iter()
                .map(|start| LyricsLine {
                    start: Duration::from_secs(*start),
                    text: start.to_string(),
                    ..Default::default()
                })
                .collect(),
        })
    }

    fn at(hit: &LyricsHit, seconds: u64) -> wire::LyricsSnapshot {
        lyrics_snapshot(
            &LyricsState::Ready,
            true,
            Some(hit),
            Duration::from_secs(seconds),
        )
    }

    #[test]
    fn lyrics_that_are_not_ready_carry_no_lines() {
        let held = synced(&[0, 5]);
        for (state, enabled, expected) in [
            (LyricsState::Missing, true, LyricsStatus::Missing),
            (LyricsState::Loading, true, LyricsStatus::Loading),
            (LyricsState::Idle, true, LyricsStatus::Idle),
            (
                LyricsState::Failed("x".to_owned()),
                true,
                LyricsStatus::Failed,
            ),
            (LyricsState::Instrumental, true, LyricsStatus::Instrumental),
            (LyricsState::Ready, false, LyricsStatus::Disabled),
        ] {
            let snapshot = lyrics_snapshot(&state, enabled, Some(&held), Duration::ZERO);
            assert_eq!(snapshot.state, expected);
            assert!(snapshot.lines.is_empty() && snapshot.source.is_none());
            assert!(snapshot.current.is_none() && snapshot.next.is_none());
        }
        let snapshot = lyrics_snapshot(&LyricsState::Instrumental, true, None, Duration::ZERO);
        assert!(snapshot.instrumental);
    }

    #[test]
    fn the_active_line_follows_the_position() {
        let held = synced(&[2, 5, 9]);
        let text = |line: Option<wire::LyricsLine>| line.map(|line| line.text);
        let before = at(&held, 1);
        assert_eq!(
            (text(before.current), text(before.next)),
            (None, Some("2".into()))
        );
        let during = at(&held, 5);
        assert_eq!(
            (text(during.current), text(during.next)),
            (Some("5".into()), Some("9".into()))
        );
        let after = at(&held, 60);
        assert_eq!(
            (text(after.current), text(after.next)),
            (Some("9".into()), None)
        );
        assert_eq!(after.source.as_deref(), Some("test"));
        assert!(after.synced);
        assert_eq!(after.lines[1].start_ms, Some(5000));
    }

    #[test]
    fn plain_lyrics_keep_their_romanization_by_line() {
        let held = hit(Sheet::Plain {
            text: "さよなら\n\nbye".to_owned(),
            romanized: Some(RomanizedText {
                text: "sayonara\n\n".to_owned(),
                ..Default::default()
            }),
        });
        let snapshot = at(&held, 3);
        assert!(!snapshot.synced);
        assert_eq!((snapshot.current, snapshot.next), (None, None));
        let lines: Vec<_> = snapshot
            .lines
            .iter()
            .map(|line| (line.text.as_str(), line.romanized.as_deref()))
            .collect();
        assert_eq!(
            lines,
            [("さよなら", Some("sayonara")), ("", None), ("bye", None)]
        );
    }

    #[test]
    fn explicit_favorite_commands_are_idempotent() {
        assert!(favorite_target(false, Switch::On));
        assert!(favorite_target(true, Switch::On));
        assert!(!favorite_target(false, Switch::Off));
        assert!(!favorite_target(true, Switch::Off));
        assert!(favorite_target(false, Switch::Toggle));
        assert!(!favorite_target(true, Switch::Toggle));
    }
}
