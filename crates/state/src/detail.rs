use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;
use std::time::Duration;

use futures::future::join_all;
use gpui::{App, Context, Entity, EventEmitter, Task};
use music::features::PlaylistOrder;
use music::{
    Album, AlbumCatalogue, AlbumDetail, ArtistRef, Contributor, ItemId, Playlist, PlaylistDetail,
    PlaylistPreview, ReleaseType, SavedArtist, Track, TrackId,
};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::catalog::{CatalogSource, album_release_ended};
use crate::{
    Io, Library, LibraryEvent, Network, Outcome, Session, SessionEvent, SessionState, Shelf,
    Sonora, Toasts, join, mosaic,
};

/// How long a released album waits before asking again while its provider still holds tracks
/// back.
const RELEASE_RETRY: Duration = Duration::from_secs(30);
/// How many times a released album is fetched again before the page settles for what it has.
const RELEASE_TRIES: u32 = 10;
/// How many albums one batch asks for their play counts, and the pause after each batch, so a
/// long playlist does not flood the provider.
const COUNT_BATCH: usize = 8;
const COUNT_PAUSE: Duration = Duration::from_millis(250);
/// How long the provider is left alone after a batch of albums failed.
const COUNT_RETRY: Duration = Duration::from_secs(60);
/// How many songs one batch asks Last.fm for, and the pause after each batch. Last.fm allows
/// about five calls a second on average, over five minutes.
const LISTENS_BATCH: usize = 4;
const LISTENS_PAUSE: Duration = Duration::from_secs(1);
/// How long Last.fm is left alone after a failed run.
const LISTENS_RETRY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Collection {
    Album,
    Playlist,
}

enum Loaded {
    Album(Arc<AlbumDetail>),
    Playlist(Arc<PlaylistDetail>),
}

/// What a playlist page found to open with before asking the provider page by page.
enum Opening {
    /// The page kept after the last whole read, read again behind it.
    Kept(PlaylistDetail),
    /// A whole read made while the pointer rested on a link to the playlist.
    Read(PlaylistDetail),
    /// Nothing, so the provider is asked as usual.
    Unread,
}

/// Whether the tracks on a page can be dragged into a new order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reorder {
    /// Not a playlist the listener edits, or one not fully loaded yet, so there is no order of
    /// theirs to change.
    Off,
    /// The listener's own playlist, on a provider that keeps no order Sonora can change. A
    /// move is turned away with a message rather than kept on this device alone.
    Unsupported,
    /// The listener's playlist whose provider orders it by its own rules, as a Navidrome smart
    /// playlist sorts by its rules. A move is turned away with a message naming the rules.
    Ruled,
    /// The rows can be moved, and the provider keeps the new order.
    On,
}

impl Reorder {
    /// What a playlist page allows, from the playlist, whether its provider keeps a new order and
    /// whether every page of it is loaded, since a move is counted against the whole playlist.
    pub fn of(playlist: Option<&Playlist>, ordered: bool, whole: bool) -> Self {
        let Some(playlist) = playlist else {
            return Self::Off;
        };
        if !playlist.owned && !playlist.collaborative {
            return Self::Off;
        }
        if playlist.read_only {
            return Self::Ruled;
        }
        match (ordered, whole) {
            (false, _) => Self::Unsupported,
            (true, true) => Self::On,
            (true, false) => Self::Off,
        }
    }
}

/// The rows a playlist page leaves out while their removal waits for its toast to go, each
/// with the place it had among the rows still shown when it left.
#[derive(Default)]
struct Withheld(Vec<(usize, Track)>);

impl Withheld {
    /// Appends `rows` to `shown`, keeping back the ones whose track `hidden` names.
    fn keep_back(
        &mut self,
        shown: &mut Vec<Track>,
        rows: impl IntoIterator<Item = Track>,
        hidden: &HashSet<TrackId>,
    ) {
        for row in rows {
            match row.id.as_ref().is_some_and(|id| hidden.contains(id)) {
                true => self.0.push((shown.len(), row)),
                false => shown.push(row),
            }
        }
    }

    /// Puts the kept-back rows of `tracks` into `shown` where they were. Every row goes back,
    /// the last one kept back first so each place counts the rows it was counted with, and the
    /// rows of other tracks are then kept back again from the whole list. A place past the end
    /// of `shown`, left by rows that went since, lands at the end.
    fn restore(&mut self, shown: &mut Vec<Track>, tracks: &HashSet<TrackId>) {
        let mut still = HashSet::new();
        for (place, row) in self.0.drain(..).rev() {
            if let Some(id) = row.id.as_ref().filter(|id| !tracks.contains(*id)) {
                still.insert(id.clone());
            }
            shown.insert(place.min(shown.len()), row);
        }
        let rows = std::mem::take(shown);
        self.keep_back(shown, rows, &still);
    }

    /// Lets go of the rows of `tracks`, which the provider has dropped.
    fn forget(&mut self, tracks: &HashSet<TrackId>) {
        self.0
            .retain(|(_, row)| !row.id.as_ref().is_some_and(|id| tracks.contains(id)));
    }
}

pub struct Header {
    pub kind: Collection,
    /// What kind of release an album is, `None` for a playlist.
    pub release: Option<ReleaseType>,
    pub title: String,
    pub artist: Option<String>,
    pub artist_refs: Vec<ArtistRef>,
    pub owner: Option<Contributor>,
    pub release_date: Option<music::ReleaseDate>,
    /// The instant the album's countdown ends, in Unix seconds.
    pub release_at: Option<i64>,
    /// The owner's name when the provider gives no id to link it to.
    pub owner_name: Option<String>,
    /// Zero when the provider does not report a count.
    pub track_count: u32,
    pub cover: Option<String>,
    /// Artwork already available while this page loads a better image.
    pub cover_preview: Option<String>,
}

/// What a detail page tells its screen beyond a redraw.
pub enum DetailEvent {
    /// A local album no longer has a page after the library changes, or it never existed
    /// because the opened file is not in the library.
    AlbumGone(ItemId),
    /// Play counts of the playlist landed, which the rows draw and may be sorted by.
    CountsChanged,
}

pub struct Detail {
    id: Option<ItemId>,
    header: Option<Header>,
    kind: Option<Collection>,
    album: Option<Album>,
    playlist: Option<Playlist>,
    tracks: Vec<Track>,
    /// Rows of the playlist left out of `tracks` while an Undo can still bring them back.
    withheld: Withheld,
    continuation: Option<String>,
    playlist_revision: Option<Vec<u8>>,
    also_like: Vec<Album>,
    more_by: bool,
    similar: Vec<SavedArtist>,
    loading: bool,
    loading_more: bool,
    loaded: bool,
    filling: bool,
    error: Option<String>,
    session: Entity<Session>,
    library: Entity<Library>,
    io: Io,
    task: Option<Task<()>>,
    request: Option<AbortHandle>,
    fill: Option<Task<()>>,
    filling_request: Option<AbortHandle>,
    mosaic: Option<Task<()>>,
    /// The quiet reload of an album whose countdown just ended.
    release: Option<Task<()>>,
    /// How many quiet reloads the released album has had.
    release_tries: u32,
    /// Whether a load of the playlist was put off while its new order waits to be written, so it
    /// runs once the order is written.
    reload_after_order: bool,
    /// Whether the rows are the kept copy, or the rows from before a change, while the whole
    /// playlist is read again behind them. They play, and edits wait for the fresh rows.
    stale: bool,
    /// The play count of each song of a playlist, read off the songs' albums, since a
    /// playlist lists its tracks without the count.
    plays: HashMap<TrackId, u64>,
    /// The albums already asked for their counts, so a reload only asks for new ones.
    plays_asked: HashSet<ItemId>,
    /// The albums that failed once, which are not asked a third time.
    plays_failed: HashSet<ItemId>,
    /// The rows `plays_asked` was last brought up to date with, see `rows_key`.
    plays_scanned: (usize, u64),
    plays_task: Option<Task<()>>,
    /// How often the listener played each song as Last.fm counted it, and when it was read, as a
    /// Unix time.
    listens: HashMap<TrackId, (u64, i64)>,
    /// The Last.fm account `listens` was counted for.
    listens_account: Option<String>,
    listens_asked: HashSet<TrackId>,
    /// The songs that failed once, which are not asked a third time.
    listens_failed: HashSet<TrackId>,
    listens_scanned: (usize, u64),
    listens_task: Option<Task<()>>,
    /// When the listening history holds each song as played, as Unix times, read once until
    /// `forget_history` drops it.
    history_plays: RefCell<Option<HashMap<TrackId, Vec<i64>>>>,
}

impl EventEmitter<DetailEvent> for Detail {}

impl Detail {
    pub fn new(
        session: Entity<Session>,
        library: Entity<Library>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedOut => {
                if !this.id.as_ref().is_some_and(ItemId::is_local) {
                    this.clear();
                    cx.notify();
                }
            }
            SessionEvent::SignedIn => {
                if let (Some(kind), Some(id)) =
                    (this.kind, this.id.clone().filter(|id| !id.is_local()))
                {
                    this.clear();
                    match kind {
                        Collection::Album => this.open_album(&id, cx),
                        Collection::Playlist => this.open_playlist(&id, cx),
                    }
                }
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline => {}
            SessionEvent::LocalChanged => {
                if let (Some(kind), Some(id)) =
                    (this.kind, this.id.clone().filter(ItemId::is_local))
                {
                    this.clear();
                    match kind {
                        Collection::Album => this.open_album(&id, cx),
                        Collection::Playlist => this.open_playlist(&id, cx),
                    }
                }
            }
        })
        .detach();

        // A page that opened while the account was still signing back in waits for it. Once the
        // session settles anywhere but signed in, there is nothing coming to wait for.
        cx.observe(&session, |this, session, cx| {
            let restoring = matches!(session.read(cx).state(), SessionState::Restoring);
            if this.loading && this.task.is_none() && !restoring {
                this.loading = false;
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&library, |this, library, event, cx| match event {
            LibraryEvent::PlaylistGone(id) if this.id.as_ref() == Some(id) => {
                this.clear();
                cx.notify();
            }
            LibraryEvent::TrackAdded { playlist }
            | LibraryEvent::PlaylistChanged(playlist)
            | LibraryEvent::PlaylistChangedRemotely(playlist, _)
                if this.id.as_ref() == Some(playlist) =>
            {
                if matches!(event, LibraryEvent::PlaylistChangedRemotely(_, Some(revision))
                    if this.playlist_revision.as_ref() == Some(revision))
                {
                    return;
                }
                // a load now would show the order the provider kept over the moves still on
                // their way, so it waits for them
                match library.read(cx).reordering(playlist) {
                    true => this.reload_after_order = true,
                    false => this.load(
                        Collection::Playlist,
                        playlist.clone(),
                        matches!(event, LibraryEvent::PlaylistChangedRemotely(..)),
                        cx,
                    ),
                }
            }
            LibraryEvent::PlaylistReordered(playlist)
                if this.id.as_ref() == Some(playlist)
                    && this.reload_after_order
                    && !library.read(cx).reordering(playlist) =>
            {
                this.load(Collection::Playlist, playlist.clone(), true, cx);
            }
            LibraryEvent::ReorderFailed(playlist) if this.id.as_ref() == Some(playlist) => {
                this.load(Collection::Playlist, playlist.clone(), false, cx);
            }
            LibraryEvent::TracksHeld { playlist, tracks } if this.id.as_ref() == Some(playlist) => {
                let held: HashSet<TrackId> = tracks.iter().cloned().collect();
                let rows = std::mem::take(&mut this.tracks);
                this.withheld.keep_back(&mut this.tracks, rows, &held);
                cx.notify();
            }
            LibraryEvent::TracksRestored { playlist, tracks }
                if this.id.as_ref() == Some(playlist) =>
            {
                let restored: HashSet<TrackId> = tracks.iter().cloned().collect();
                this.withheld.restore(&mut this.tracks, &restored);
                this.keep_page(cx);
                cx.notify();
            }
            LibraryEvent::TracksDropped { playlist, tracks }
                if this.id.as_ref() == Some(playlist) =>
            {
                let dropped: HashSet<TrackId> = tracks.iter().cloned().collect();
                this.withheld.forget(&dropped);
                this.tracks
                    .retain(|shown| !shown.id.as_ref().is_some_and(|id| dropped.contains(id)));
                this.keep_page(cx);
                cx.notify();
            }
            LibraryEvent::TracksHidden(ids) => {
                let before = this.tracks.len();
                this.tracks
                    .retain(|track| !track.id.as_ref().is_some_and(|id| ids.contains(id)));
                if this.tracks.len() != before {
                    cx.notify();
                }
            }
            _ => {}
        })
        .detach();

        cx.observe(&library, |this, library, cx| {
            let Some(id) = this.id.clone() else {
                return;
            };
            let Some(mut playlist) = library.read(cx).playlist(&id).cloned() else {
                return;
            };
            if playlist.cover.is_none() {
                playlist.cover = this.playlist.as_ref().and_then(|shown| shown.cover.clone());
            }
            // Deezer's library listing names no owner, so the one the page loaded stays.
            if playlist.owner.is_empty()
                && let Some(shown) = this.playlist.as_ref()
            {
                playlist.owner.clone_from(&shown.owner);
            }
            if this.playlist.as_ref() == Some(&playlist) {
                return;
            }
            this.header = Some(playlist_header(&playlist));
            this.playlist = Some(playlist);
            cx.notify();
        })
        .detach();

        Self {
            id: None,
            header: None,
            kind: None,
            album: None,
            playlist: None,
            tracks: Vec::new(),
            withheld: Withheld::default(),
            continuation: None,
            playlist_revision: None,
            also_like: Vec::new(),
            more_by: false,
            similar: Vec::new(),
            loading: false,
            loading_more: false,
            loaded: false,
            filling: false,
            error: None,
            session,
            library,
            io,
            task: None,
            request: None,
            fill: None,
            filling_request: None,
            mosaic: None,
            release: None,
            release_tries: 0,
            reload_after_order: false,
            stale: false,
            plays: HashMap::new(),
            plays_asked: HashSet::new(),
            plays_failed: HashSet::new(),
            plays_scanned: (0, 0),
            plays_task: None,
            listens: HashMap::new(),
            listens_account: None,
            listens_asked: HashSet::new(),
            listens_failed: HashSet::new(),
            listens_scanned: (0, 0),
            listens_task: None,
            history_plays: RefCell::default(),
        }
    }

    pub fn id(&self) -> Option<&ItemId> {
        self.id.as_ref()
    }

    /// Whether the page is an album or a playlist, known from the moment it opens, before its
    /// header arrives.
    pub fn kind(&self) -> Option<Collection> {
        self.kind
    }

    pub fn header(&self) -> Option<&Header> {
        self.header.as_ref()
    }

    pub fn album(&self) -> Option<&Album> {
        self.album.as_ref()
    }

    pub fn playlist(&self) -> Option<&Playlist> {
        self.playlist.as_ref()
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// What the provider lists as related to the page's album, with more from the same
    /// artist first and similar artists' releases topping the rail up, filled in behind
    /// the tracks.
    pub fn also_like(&self) -> &[Album] {
        &self.also_like
    }

    /// True when every release in `also_like` shares an artist with the page's album, so
    /// the rail holds more by that artist rather than suggestions.
    pub fn more_by(&self) -> bool {
        self.more_by
    }

    /// The artists the provider lists as similar to the page's artist, filling the
    /// rail's artists tab.
    pub fn similar(&self) -> &[SavedArtist] {
        &self.similar
    }

    /// Whether the recommendations are still on their way, after the tracks have already
    /// put the page up.
    pub fn is_filling(&self) -> bool {
        self.filling
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Whether the playlist is showing only the first rows of its initial load.
    pub fn previewing_playlist(&self) -> bool {
        self.kind == Some(Collection::Playlist) && self.loading && !self.tracks.is_empty()
    }

    /// Whether all playlist rows are available for edits that rely on the full list.
    pub fn playlist_tracks_complete(&self) -> bool {
        self.kind == Some(Collection::Playlist)
            && self.loaded
            && !self.loading
            && !self.loading_more
            && self.continuation.is_none()
            && self.error.is_none()
            && !self.stale
    }

    /// Appends provider pages in sequence while keeping the first page immediately usable.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading_more {
            return;
        }
        let Some(continuation) = self.continuation.clone() else {
            return;
        };
        let Some(id) = self.id.as_ref() else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(id)) else {
            return;
        };

        self.loading_more = true;
        cx.notify();

        let request = self
            .io
            .spawn(async move { catalog.playlist_continuation(&continuation).await });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;
            this.update(cx, |this, cx| {
                this.loading_more = false;
                this.request = None;
                match loaded {
                    Ok((tracks, continuation)) => {
                        this.take_rows(tracks, cx);
                        this.continuation = continuation;
                        if let Some(playlist) = this.playlist.as_mut()
                            && playlist.track_count < this.tracks.len() as u32
                        {
                            playlist.track_count = this.tracks.len() as u32;
                            this.header = Some(playlist_header(playlist));
                        }
                        if this.continuation.is_none() {
                            this.keep_page(cx);
                        }
                        this.load_more(cx);
                    }
                    Err(error) => log::warn!("detail: cannot load more playlist tracks: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Whether the page's rows can be moved into a new order.
    pub fn reorder(&self, cx: &App) -> Reorder {
        let Some(id) = self.id.as_ref() else {
            return Reorder::Off;
        };
        if self.kind != Some(Collection::Playlist) {
            return Reorder::Off;
        }
        let ordered = self
            .session
            .read(cx)
            .features_of(Shelf::of(id))
            .has::<dyn PlaylistOrder>();
        let offline = Network::lost(cx) && !id.is_local();
        let whole = self.playlist_tracks_complete() && !offline;
        Reorder::of(self.playlist.as_ref(), ordered, whole)
    }

    /// Moves the playlist's row `from` to `to`, counted after the move, at once on the page,
    /// and answers whether it moved. The library writes the new order once the listener pauses,
    /// so several moves go to the provider as one change, and the page loads again if the
    /// provider refuses it. A page with a row that has no id cannot name what it shows, so it
    /// moves nothing.
    pub fn move_track(&mut self, from: usize, to: usize, cx: &mut Context<Self>) -> bool {
        if to >= self.tracks.len() {
            return false;
        }
        let gap = match to > from {
            true => to + 1,
            false => to,
        };
        self.move_tracks(&[from], gap, cx).is_some()
    }

    /// Moves the playlist's rows `rows` together into `gap`, the place before row `gap` counted
    /// before the move, and answers where the first of them landed. The rows keep their order
    /// among themselves, and the library writes the new order as one change, as a single move
    /// does.
    pub fn move_tracks(
        &mut self,
        rows: &[usize],
        gap: usize,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.reorder(cx) != Reorder::On {
            return None;
        }
        if rows.iter().any(|&row| row >= self.tracks.len()) {
            return None;
        }
        let playlist_id = self.id.clone()?;
        let seen = self
            .tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<Option<Vec<TrackId>>>()?;
        let mut wanted = seen.clone();
        let at = music::order::move_items(&mut wanted, rows, gap)?;
        self.library.update(cx, |library, cx| {
            library.reorder_playlist(playlist_id, seen, wanted, cx);
        });
        let landed = music::order::move_items(&mut self.tracks, rows, gap);
        debug_assert_eq!(landed, Some(at));
        self.keep_page(cx);
        cx.notify();
        Some(at)
    }

    pub fn remove_from_playlist(&mut self, track_id: TrackId, cx: &mut Context<Self>) {
        self.remove_tracks_from_playlist(vec![track_id], cx);
    }

    /// Takes every copy of the named tracks out of the playlist on the page. The library is
    /// told about each row the page shows of them, so its count and Undo cover every copy.
    pub fn remove_tracks_from_playlist(&mut self, track_ids: Vec<TrackId>, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.id.clone() else {
            log::warn!("detail: cannot remove a track without a playlist");
            return;
        };
        if self
            .playlist
            .as_ref()
            .is_some_and(|playlist| playlist.read_only)
        {
            Toasts::show(Outcome::Info, "toast-playlist-ruled", cx);
            return;
        }
        if !self.playlist_tracks_complete() {
            Toasts::show(Outcome::Info, "toast-playlist-load-before-removing", cx);
            return;
        }
        let named: HashSet<&TrackId> = track_ids.iter().collect();
        let mut rows: Vec<TrackId> = self
            .tracks
            .iter()
            .filter_map(|track| track.id.clone())
            .filter(|id| named.contains(id))
            .collect();
        let mut counted: HashSet<TrackId> = rows.iter().cloned().collect();
        let unseen: Vec<TrackId> = track_ids
            .iter()
            .filter(|id| counted.insert((*id).clone()))
            .cloned()
            .collect();
        rows.extend(unseen);
        self.library.update(cx, |library, cx| {
            library.remove_tracks_from_playlist(playlist_id, rows, cx);
        });
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Loads what the page already shows again, which is how a screen retries after a failure.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let (Some(kind), Some(id)) = (self.kind, self.id.clone()) else {
            return;
        };
        if kind == Collection::Playlist && self.loaded && self.error.is_some() {
            self.load(kind, id, true, cx);
            return;
        }
        match kind {
            Collection::Album => self.open_album(&id, cx),
            Collection::Playlist => self.open_playlist(&id, cx),
        }
    }

    /// Drops the page and fetches it again from the provider, past the catalog cache, so it
    /// shows its loading state until the new header and rows land.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (Some(kind), Some(id)) = (self.kind, self.id.clone()) else {
            return;
        };
        self.clear();
        self.id = Some(id.clone());
        self.kind = Some(kind);
        self.load(kind, id, true, cx);
    }

    /// Fetches the album again once its countdown has ended. The header and rows stay on screen
    /// and the released copy replaces them when it lands, so the page never shows its loading
    /// state. Nothing happens while the countdown still runs.
    pub fn reload_released_album(&mut self, cx: &mut Context<Self>) {
        let Some(header) = self
            .header
            .as_mut()
            .filter(|header| album_release_ended(header.release_at))
        else {
            return;
        };
        header.release_at = None;
        self.release_tries = 0;
        self.reload_released(Duration::ZERO, cx);
        cx.notify();
    }

    /// Asks the provider for the released album after `wait`, and again every
    /// [`RELEASE_RETRY`] while some of its tracks still cannot play, up to [`RELEASE_TRIES`]
    /// times. A provider often unlocks the tracks a little after the announced instant.
    fn reload_released(&mut self, wait: Duration, cx: &mut Context<Self>) {
        let (Some(Collection::Album), Some(id)) = (self.kind, self.id.clone()) else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            return;
        };
        let io = self.io.clone();
        self.release = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let request = io.spawn({
                let id = id.clone();
                async move {
                    catalog.invalidate_album(id.as_str()).await;
                    catalog.album(id.as_str()).await
                }
            });
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                if this.kind != Some(Collection::Album) || this.id.as_ref() != Some(&id) {
                    return;
                }
                match loaded {
                    Ok(detail) => this.adopt(Loaded::Album(detail), cx),
                    Err(error) => log::warn!("detail: cannot reload a released album: {error:#}"),
                }
                this.release_tries += 1;
                let held = this.tracks.iter().any(|track| !track.playable);
                if held && this.release_tries < RELEASE_TRIES {
                    this.reload_released(RELEASE_RETRY, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn open_album(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let known = library.album(id).cloned();
        let header = known.as_ref().map(album_header);
        if self.open(Collection::Album, id, header, cx) && !self.loaded {
            self.album = known;
        }
    }

    pub fn open_playlist(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let mut known = self.library.read(cx).playlist(id).cloned();
        let header = known.as_ref().map(playlist_header);
        if !self.open(Collection::Playlist, id, header, cx) {
            return;
        }
        if self.loaded
            && let Some(known) = known.as_mut()
        {
            if known.cover.is_none() {
                known.cover = self
                    .playlist
                    .as_ref()
                    .and_then(|playlist| playlist.cover.clone());
            }
            self.header = Some(playlist_header(known));
        }
        self.playlist = known.or_else(|| self.playlist.take());
    }

    fn open(
        &mut self,
        kind: Collection,
        id: &ItemId,
        known: Option<Header>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.shows(kind, id) {
            self.reload_released_album(cx);
            return false;
        }

        self.clear();
        self.id = Some(id.to_owned());
        self.kind = Some(kind);
        self.header = known;
        // a kept or cached copy holds the order from before moves still on their way
        self.reload_after_order = self.library.read(cx).reordering(id);

        // With no network, or none allowed, a downloaded page opens from its kept copy.
        let offline = Network::lost(cx) && !id.is_local();
        let catalog = self
            .session
            .read(cx)
            .catalog(Shelf::of(id))
            .filter(|_| !offline);
        let Some(catalog) = catalog else {
            if let Some(kept) = kept(kind, id, cx) {
                self.adopt(kept, cx);
            } else if id.is_local() {
                // No local library exists at all, so the page can never come.
                self.clear();
                cx.emit(DetailEvent::AlbumGone(id.clone()));
                cx.notify();
                return true;
            }
            // Signing back in reopens the page, so until then it reads as loading.
            let restoring = matches!(self.session.read(cx).state(), SessionState::Restoring);
            self.loading = restoring && !offline && self.tracks.is_empty();
            cx.notify();
            return true;
        };
        let cached = match kind {
            Collection::Album => catalog.peek_album(id.as_str()).map(Loaded::Album),
            Collection::Playlist => None,
        };
        if let Some(cached) = cached {
            self.adopt(cached, cx);
            cx.notify();
            return true;
        }

        self.load(kind, id.to_owned(), false, cx);
        true
    }

    /// Fetches the page from the catalog. A `fresh` load drops the cached page first, and an
    /// album's rails with it, so the provider is asked again.
    fn load(&mut self, kind: Collection, id: ItemId, fresh: bool, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            cx.notify();
            return;
        };
        self.task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.loading_more = false;
        self.reload_after_order = self.library.read(cx).reordering(&id);
        self.error = None;
        self.stale = false;
        match kind {
            Collection::Playlist if !self.tracks.is_empty() => self.renew(id, catalog, cx),
            Collection::Playlist if !fresh => self.open_kept(id, catalog, cx),
            _ => self.fetch(kind, id, fresh, catalog, cx),
        }
    }

    /// Opens a playlist from the page kept after its last whole read and reads it again behind
    /// that. With no kept page it waits for a read made ahead of the press when one is on its
    /// way, and otherwise asks the provider as usual.
    fn open_kept(&mut self, id: ItemId, catalog: Arc<CatalogSource>, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let read = self.io.spawn({
            let (catalog, id) = (catalog.clone(), id.clone());
            async move {
                if let Some(kept) = catalog.kept_playlist(&id).await {
                    return Ok(Opening::Kept(kept));
                }
                match catalog.reading_ahead(&id) {
                    true => catalog.renew_playlist(&id).await.map(Opening::Read),
                    false => Ok(Opening::Unread),
                }
            }
        });
        self.request = Some(read.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let opened = join(read).await.unwrap_or(Opening::Unread);
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                this.request = None;
                match opened {
                    Opening::Kept(kept) => {
                        this.loading = false;
                        this.adopt(Loaded::Playlist(Arc::new(kept)), cx);
                        this.renew(id, catalog, cx);
                    }
                    Opening::Read(whole) => {
                        this.loading = false;
                        this.adopt(Loaded::Playlist(Arc::new(whole)), cx);
                        cx.notify();
                    }
                    Opening::Unread => this.fetch(Collection::Playlist, id, false, catalog, cx),
                }
            })
            .ok();
        }));
    }

    /// Reads the whole playlist behind the rows the page shows, which stay playable, and puts
    /// it in their place once every row is in. A read made while the pointer rested on a link to
    /// the playlist stands in for it. A failure leaves the rows as they are.
    fn renew(&mut self, id: ItemId, catalog: Arc<CatalogSource>, cx: &mut Context<Self>) {
        self.loading = false;
        self.stale = true;
        cx.notify();
        let request = self
            .io
            .spawn(async move { catalog.renew_playlist(&id).await });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;
            this.update(cx, |this, cx| {
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(detail) => {
                        this.stale = false;
                        this.adopt(Loaded::Playlist(Arc::new(detail)), cx);
                    }
                    Err(reason) => log::warn!("detail: cannot load the playlist again: {reason}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Keeps the playlist for the next time it opens once the page holds every row of it,
    /// fresh, which is after it listed the playlist to the end or changed it.
    fn keep_page(&self, cx: &App) {
        let (Some(id), Some(playlist)) = (self.id.as_ref(), self.playlist.clone()) else {
            return;
        };
        if !self.playlist_tracks_complete() {
            return;
        }
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(id)) else {
            return;
        };
        let tracks = self.tracks.clone();
        drop(
            self.io
                .spawn(async move { catalog.keep_playlist(playlist, tracks).await }),
        );
    }

    /// Asks the provider for the page, showing the loading state until it lands. A playlist
    /// shows its first rows as the provider sends them.
    fn fetch(
        &mut self,
        kind: Collection,
        id: ItemId,
        fresh: bool,
        catalog: Arc<CatalogSource>,
        cx: &mut Context<Self>,
    ) {
        self.loading = true;
        cx.notify();

        let local = id
            .is_local()
            .then(|| self.session.read(cx).local_client())
            .flatten();
        let (preview, mut batches) = mpsc::channel(2);
        let preview = (kind == Collection::Playlist && self.tracks.is_empty()).then_some(preview);
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                match kind {
                    Collection::Album => {
                        if let Some(client) = local
                            && !client
                                .all_albums()
                                .await?
                                .iter()
                                .any(|album| album.id == id)
                        {
                            return Ok(None);
                        }
                        if fresh {
                            catalog.invalidate_album(id.as_str()).await;
                            catalog.invalidate_album_catalogue(id.as_str()).await;
                        }
                        catalog
                            .album(id.as_str())
                            .await
                            .map(Loaded::Album)
                            .map(Some)
                    }
                    Collection::Playlist => {
                        let detail = match preview {
                            Some(out) => catalog.playlist_with_preview(id.as_str(), out).await?,
                            None => catalog.playlist(id.as_str()).await?,
                        };
                        Ok(Some(Loaded::Playlist(detail)))
                    }
                }
            }
        });
        self.request = Some(request.abort_handle());

        self.task = Some(cx.spawn(async move |this, cx| {
            while let Some(batch) = batches.recv().await {
                if this
                    .update(cx, |this, cx| this.preview_playlist(batch, cx))
                    .is_err()
                {
                    return;
                }
            }
            let loaded = join(request).await;

            this.update(cx, |this, cx| {
                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(Some(detail)) => {
                        this.adopt(detail, cx);
                        this.keep_page(cx);
                    }
                    Ok(None) => {
                        this.clear();
                        cx.emit(DetailEvent::AlbumGone(id));
                    }
                    Err(reason) => match kept(kind, &id, cx) {
                        Some(kept) => this.adopt(kept, cx),
                        None => {
                            this.error = Some(reason);
                            this.load_more(cx);
                        }
                    },
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Adds ready rows while retaining the load in progress until the full snapshot arrives.
    fn preview_playlist(&mut self, batch: PlaylistPreview, cx: &mut Context<Self>) {
        if self.tracks.is_empty() {
            let mut playlist = batch.playlist;
            playlist.cover = self.playlist_cover(&playlist, cx);
            self.header = Some(playlist_header(&playlist));
            self.playlist = Some(playlist);
        }
        self.take_rows(batch.tracks, cx);
        cx.notify();
    }

    /// Appends rows the provider listed for the playlist on the page, leaving out the ones
    /// whose removal waits for its toast to go.
    fn take_rows(&mut self, rows: impl IntoIterator<Item = Track>, cx: &App) {
        let hidden = match self.id.as_ref() {
            Some(id) => self.library.read(cx).withheld(id),
            None => HashSet::new(),
        };
        self.withheld.keep_back(&mut self.tracks, rows, &hidden);
    }

    /// Reuses a library cover or disk mosaic when the provider's playlist has no usable cover.
    /// Each cover is checked on its own, so a mosaic deleted from disk gives way to the next.
    fn playlist_cover(&self, playlist: &Playlist, cx: &Context<Self>) -> Option<String> {
        let cache = mosaic::cache();
        let known = self.library.read(cx).playlist(&playlist.id);
        [
            playlist.cover.as_ref(),
            known.and_then(|known| known.cover.as_ref()),
        ]
        .into_iter()
        .flatten()
        .find(|cover| cache.available(cover))
        .cloned()
        .or_else(|| cache.cached(&playlist.id, playlist.track_count))
    }

    fn paint_mosaic(&mut self, playlist: &Playlist, tracks: &[Track], cx: &mut Context<Self>) {
        let covers = music::distinct_covers(tracks, mosaic::TILES);
        if covers.len() < mosaic::TILES {
            return;
        }

        let id = playlist.id.clone();
        let stamp = playlist.track_count;
        let io = self.io.clone();
        let http = cx.http_client();
        self.mosaic = Some(cx.spawn(async move |this, cx| {
            let built = join(
                io.spawn(async move { mosaic::build(http, id.as_str(), stamp, covers).await }),
            )
            .await;

            this.update(cx, |this, cx| match built {
                Ok(cover) => {
                    if let Some(header) = this.header.as_mut() {
                        header.cover = Some(cover.clone());
                    }
                    if let Some(playlist) = this.playlist.as_mut() {
                        playlist.cover = Some(cover);
                    }
                    cx.notify();
                }
                Err(error) => log::warn!("detail: cannot build a mosaic: {error:#}"),
            })
            .ok();
        }));
    }

    fn shows(&self, kind: Collection, id: &ItemId) -> bool {
        let same = self.kind == Some(kind) && self.id.as_ref() == Some(id);
        same && (self.loading || self.loaded)
    }

    fn adopt(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        match loaded {
            Loaded::Album(detail) => {
                let mut header = album_header(&detail.album);
                header.release_at = detail.release_at;
                if let Some(previous) = self.header.as_ref().and_then(|header| header.cover.clone())
                {
                    if header.cover.is_none() {
                        header.cover = Some(previous);
                    } else if header.cover.as_ref() != Some(&previous) {
                        header.cover_preview = Some(previous);
                    }
                }
                self.header = Some(header);
                self.album = Some(detail.album.clone());
                self.tracks = detail
                    .tracks
                    .iter()
                    .filter(|track| {
                        !track
                            .id
                            .as_ref()
                            .is_some_and(|id| self.library.read(cx).local_track_hidden(id))
                    })
                    .cloned()
                    .collect();
                self.continuation = None;
                self.fill(cx);
            }
            Loaded::Playlist(detail) => {
                let mut playlist = detail.playlist.clone();
                playlist.cover = self.playlist_cover(&playlist, cx);
                if playlist.cover.is_none() {
                    self.paint_mosaic(&playlist, &detail.tracks, cx);
                }
                self.header = Some(playlist_header(&playlist));
                self.playlist = Some(playlist);
                self.tracks.clear();
                self.withheld = Withheld::default();
                self.take_rows(detail.tracks.iter().cloned(), cx);
                self.continuation = detail.continuation.clone();
                self.playlist_revision.clone_from(&detail.playlist.revision);
            }
        }
        self.loaded = true;
        self.load_more(cx);
    }

    fn clear(&mut self) {
        self.task = None;
        self.fill = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        if let Some(request) = self.filling_request.take() {
            request.abort();
        }
        self.mosaic = None;
        self.release = None;
        self.release_tries = 0;
        self.stale = false;
        self.id = None;
        self.header = None;
        self.kind = None;
        self.album = None;
        self.playlist = None;
        self.tracks.clear();
        self.withheld = Withheld::default();
        self.continuation = None;
        self.playlist_revision = None;
        self.also_like.clear();
        self.more_by = false;
        self.similar.clear();
        self.loading = false;
        self.loading_more = false;
        self.loaded = false;
        self.filling = false;
        self.error = None;
        self.plays.clear();
        self.plays_asked.clear();
        self.plays_failed.clear();
        self.plays_scanned = (0, 0);
        self.plays_task = None;
        self.listens.clear();
        self.listens_account = None;
        self.listens_asked.clear();
        self.listens_failed.clear();
        self.listens_scanned = (0, 0);
        self.listens_task = None;
    }

    /// The play count of `track`, once `want_plays` read it off its album.
    pub fn plays(&self, track: &TrackId) -> Option<u64> {
        self.plays.get(track).copied()
    }

    /// Reads the play counts of the playlist's songs off their albums, for a provider
    /// whose playlists leave the count out. Only albums not asked yet are fetched, a few at a
    /// time, and the counts show as each batch lands. Cheap to call on every frame while a run
    /// is under way, and a walk of the rows otherwise.
    pub fn want_plays(&mut self, cx: &mut Context<Self>) {
        if self.plays_task.is_some() || self.kind != Some(Collection::Playlist) {
            return;
        }
        let scan = rows_key(&self.tracks);
        if self.plays_scanned == scan {
            return;
        }
        let Some(id) = self.id.clone() else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            return;
        };
        self.plays_scanned = scan;
        let asked = &mut self.plays_asked;
        let albums: Vec<ItemId> = self
            .tracks
            .iter()
            .filter(|track| track.meta.playcount.is_none())
            .filter_map(|track| track.album_id.clone())
            .filter(|album| asked.insert(album.clone()))
            .collect();
        if albums.is_empty() {
            return;
        }

        let io = self.io.clone();
        // A failure, such as a rate limit, puts the albums left back and holds the task for
        // `COUNT_RETRY`, so the provider is not asked on every frame, then asks again. A failed
        // album gets one more try.
        self.plays_task = Some(cx.spawn(async move |this, cx| {
            for (index, batch) in albums.chunks(COUNT_BATCH).enumerate() {
                let catalog = catalog.clone();
                let batch = batch.to_vec();
                let read = io.spawn(async move {
                    let read = batch.iter().map(|album| catalog.album(album.as_str()));
                    let mut found = Vec::new();
                    let mut failed = Vec::new();
                    for (album, read) in batch.iter().zip(join_all(read).await) {
                        match read {
                            Ok(read) => found.extend(read.tracks.iter().filter_map(|track| {
                                Some((track.id.clone()?, track.meta.playcount?))
                            })),
                            Err(error) => {
                                log::warn!("detail: cannot read album plays: {error:#}");
                                failed.push(album.clone());
                            }
                        }
                    }
                    tokio::time::sleep(COUNT_PAUSE).await;
                    (found, failed)
                });
                let Ok((found, failed)) = read.await else {
                    return;
                };
                let unasked = match failed.is_empty() {
                    true => &[][..],
                    false => albums.get((index + 1) * COUNT_BATCH..).unwrap_or_default(),
                };
                let current = this.update(cx, |this, cx| {
                    let current = this.id.as_ref() == Some(&id);
                    if current {
                        this.plays.extend(found);
                        // an album that fails twice is given up, so it cannot hold back the rest
                        let mut again: Vec<&ItemId> = unasked.iter().collect();
                        for album in &failed {
                            if this.plays_failed.insert(album.clone()) {
                                again.push(album);
                            }
                        }
                        for album in again {
                            this.plays_asked.remove(album);
                            this.plays_scanned = (0, 0);
                        }
                        cx.emit(DetailEvent::CountsChanged);
                    }
                    current
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
                if !failed.is_empty() {
                    cx.background_executor().timer(COUNT_RETRY).await;
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.plays_task = None;
                this.want_plays(cx);
            })
            .ok();
        }));
    }

    /// How often the listener played `track`. While a Last.fm account is linked, it is the count
    /// Last.fm gave once `want_listens` asked, plus the plays the history recorded from the
    /// second it asked: Last.fm learns of a play only once it is scrobbled, and is not asked
    /// again. A play that started before the ask and was scrobbled after it is missed until the
    /// playlist is read again.
    /// Without Last.fm, it is how often the listening history holds the song.
    pub fn listens(&self, track: &TrackId, cx: &App) -> Option<u64> {
        let sonora = Sonora::global(cx);
        let read = match sonora.scrobbling.read(cx).lastfm_account() {
            // counts of an account linked before stay hidden until `want_listens` drops them
            Some(account) if self.listens_account.as_deref() != Some(account) => return None,
            Some(_) => Some(*self.listens.get(track)?),
            None => None,
        };
        let mut plays = self.history_plays.borrow_mut();
        let plays = plays.get_or_insert_with(|| played_at(sonora.history.read(cx).tracks()));
        let times = plays.get(track).map_or(&[][..], Vec::as_slice);
        match read {
            Some((count, read_at)) => {
                Some(count + times.iter().filter(|&&at| at >= read_at).count() as u64)
            }
            None => (!times.is_empty()).then_some(times.len() as u64),
        }
    }

    /// Drops what the listening history was read as, so the next count reads it again. Call it
    /// whenever the history changes.
    pub fn forget_history(&self) {
        self.history_plays.borrow_mut().take();
    }

    /// Asks Last.fm how often the listener played each song of the playlist not asked yet, a
    /// few per batch, while an account is linked there. The listening history needs no
    /// loading. Cheap to call on every frame while a run is under way, and a walk of the rows
    /// otherwise.
    pub fn want_listens(&mut self, cx: &mut Context<Self>) {
        if self.kind != Some(Collection::Playlist) {
            return;
        }
        let Some((service, account)) = Sonora::global(cx).scrobbling.read(cx).lastfm() else {
            // an unlinked account is asked no more, and a relink asks every song again
            self.listens_task = None;
            self.listens_asked.clear();
            self.listens_failed.clear();
            self.listens_scanned = (0, 0);
            return;
        };
        if self.listens_account.as_deref() != Some(account.name.as_str()) {
            self.listens_account = Some(account.name.clone());
            self.listens.clear();
            self.listens_asked.clear();
            self.listens_failed.clear();
            self.listens_scanned = (0, 0);
            self.listens_task = None;
        }
        if self.listens_task.is_some() {
            return;
        }
        let scan = rows_key(&self.tracks);
        if self.listens_scanned == scan {
            return;
        }
        let Some(id) = self.id.clone() else {
            return;
        };
        self.listens_scanned = scan;
        let asked = &mut self.listens_asked;
        let songs: Vec<(TrackId, String, String)> = self
            .tracks
            .iter()
            .filter_map(|track| {
                let song = track.id.clone()?;
                let artist = track
                    .artist_refs
                    .first()
                    .map_or(&*track.artists, |artist| artist.name.as_str());
                asked
                    .insert(song.clone())
                    .then(|| (song, artist.to_owned(), track.name.to_string()))
            })
            .collect();
        if songs.is_empty() {
            return;
        }

        let io = self.io.clone();
        // A failure, such as a refused key or a rate limit, puts the songs left back and holds
        // the task for `LISTENS_RETRY`, so Last.fm is not asked on every frame, then asks again.
        // A failed song gets one more try.
        self.listens_task = Some(cx.spawn(async move |this, cx| {
            for (index, batch) in songs.chunks(LISTENS_BATCH).enumerate() {
                let service = service.clone();
                let account = account.clone();
                let batch = batch.to_vec();
                let read = io.spawn(async move {
                    // Taken before the request, in seconds as the history times its plays. A
                    // play that starts from then on cannot be scrobbled yet, so `listens` adds
                    // it to the count.
                    let read_at = crate::playlist_pages::now() / 1_000;
                    let asked = batch.iter().map(|(song, artist, title)| {
                        let (service, account) = (&service, &account);
                        async move { (song.clone(), service.listens(account, artist, title).await) }
                    });
                    let mut found = Vec::new();
                    let mut failed = Vec::new();
                    for (song, listens) in join_all(asked).await {
                        match listens {
                            // a song Last.fm does not know was never scrobbled
                            Ok(listens) => found.push((song, (listens.unwrap_or(0), read_at))),
                            Err(error) => {
                                log::warn!("detail: cannot read listens from last.fm: {error:#}");
                                failed.push(song);
                            }
                        }
                    }
                    tokio::time::sleep(LISTENS_PAUSE).await;
                    (found, failed)
                });
                let Ok((found, failed)) = read.await else {
                    return;
                };
                let unasked = match failed.is_empty() {
                    true => &[][..],
                    false => songs.get((index + 1) * LISTENS_BATCH..).unwrap_or_default(),
                };
                let current = this.update(cx, |this, cx| {
                    let current = this.id.as_ref() == Some(&id);
                    if current {
                        this.listens.extend(found);
                        // a song that fails twice is given up, so it cannot hold back the rest
                        let mut again: Vec<&TrackId> =
                            unasked.iter().map(|(song, _, _)| song).collect();
                        for song in &failed {
                            if this.listens_failed.insert(song.clone()) {
                                again.push(song);
                            }
                        }
                        for song in again {
                            this.listens_asked.remove(song);
                            this.listens_scanned = (0, 0);
                        }
                        cx.emit(DetailEvent::CountsChanged);
                    }
                    current
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
                if !failed.is_empty() {
                    cx.background_executor().timer(LISTENS_RETRY).await;
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.listens_task = None;
                this.want_listens(cx);
            })
            .ok();
        }));
    }

    /// Asks the provider for the rest of an album page once its tracks are up: related
    /// releases, with more from the same artist and similar artists beside them. A provider
    /// that answers
    /// everything in `album` has nothing to add here and the page stays as it is.
    fn fill(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        let artist = self.album.as_ref().and_then(|album| {
            album
                .artist_refs
                .iter()
                .find_map(|artist| artist.id.clone())
        });
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of(&id)) else {
            return;
        };
        if let Some(catalogue) = catalog.peek_album_catalogue(id.as_str()) {
            self.absorb(&catalogue);
            return;
        }

        self.filling = true;
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                catalog
                    .album_catalogue(id.as_str(), artist.as_ref().map(ItemId::as_str))
                    .await
            }
        });
        self.filling_request = Some(request.abort_handle());
        self.fill = Some(cx.spawn(async move |this, cx| {
            let filled = join(request).await;

            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }

                this.filling = false;
                this.filling_request = None;
                match filled {
                    Ok(catalogue) => this.absorb(&catalogue),
                    Err(error) => log::warn!("detail: cannot fill the page: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Puts the catalogue over the tracks. Every list replaces what the page held, and
    /// an empty one leaves that part of the page alone.
    fn absorb(&mut self, catalogue: &AlbumCatalogue) {
        if catalogue.is_empty() {
            return;
        }
        if !catalogue.also_like.is_empty() {
            self.also_like = catalogue.also_like.clone();
            self.more_by = self
                .album
                .as_ref()
                .is_some_and(|page| self.also_like.iter().all(|album| album.shares_artist(page)));
        }
        if !catalogue.similar.is_empty() {
            self.similar = catalogue.similar.clone();
        }
    }
}

fn album_header(album: &Album) -> Header {
    Header {
        kind: Collection::Album,
        release: Some(album.release_type),
        title: album.name.clone(),
        artist: Some(album.artists.clone()),
        artist_refs: album.artist_refs.clone(),
        owner: None,
        release_date: album
            .release_date
            .or_else(|| music::ReleaseDate::from_parts(album.year, 0, 0)),
        release_at: None,
        owner_name: None,
        track_count: album.track_count,
        cover: album.cover_large.clone().or_else(|| album.cover.clone()),
        cover_preview: album.cover.clone().filter(|cover| {
            album
                .cover_large
                .as_ref()
                .is_some_and(|large| large != cover)
        }),
    }
}

fn playlist_header(playlist: &Playlist) -> Header {
    let owner = match playlist.owner_id.is_empty() {
        true => None,
        false => Some(Contributor {
            id: playlist.owner_id.clone(),
            name: playlist.owner.clone(),
            avatar: None,
        }),
    };
    let owner_name = match owner.is_some() {
        true => None,
        false => Some(playlist.owner.clone()).filter(|name| !name.is_empty()),
    };

    Header {
        kind: Collection::Playlist,
        release: None,
        title: playlist.name.clone(),
        artist: None,
        artist_refs: Vec::new(),
        owner,
        release_date: None,
        release_at: None,
        owner_name,
        track_count: playlist.track_count,
        cover: playlist.cover.clone(),
        cover_preview: None,
    }
}

/// The downloaded copy of an album or playlist, which stands in for its page while the provider
/// is out of reach.
fn kept(kind: Collection, id: &ItemId, cx: &App) -> Option<Loaded> {
    let downloads = cx.try_global::<Sonora>()?.downloads.read(cx);
    match kind {
        Collection::Album => downloads
            .album_detail(id)
            .map(|detail| Loaded::Album(Arc::new(detail))),
        Collection::Playlist => downloads
            .playlist_detail(id)
            .map(|detail| Loaded::Playlist(Arc::new(detail))),
    }
}

/// A key that changes whenever a playlist's songs change, even one in the middle. Rows are
/// refilled in place, so where they sit tells nothing.
fn rows_key(tracks: &[Track]) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    for track in tracks {
        track.id.hash(&mut hasher);
    }
    (tracks.len(), hasher.finish())
}

/// When the listening history holds each song as played, as Unix times. A play with no time
/// still counts, as played at the start of the epoch.
fn played_at(history: &[Track]) -> HashMap<TrackId, Vec<i64>> {
    let mut plays: HashMap<TrackId, Vec<i64>> = HashMap::new();
    for track in history {
        if let Some(id) = &track.id {
            plays
                .entry(id.clone())
                .or_default()
                .push(track.added_at.unwrap_or(0));
        }
    }
    plays
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(owned: bool) -> Playlist {
        Playlist {
            revision: None,
            id: ItemId::provider("p"),
            name: "Mix".into(),
            owner: String::new(),
            owner_id: String::new(),
            owned,
            collaborative: false,
            blend: false,
            public: false,
            cover: None,
            cover_origin: music::CoverOrigin::Unknown,
            track_count: 3,
            modified_at: None,
            read_only: false,
        }
    }

    #[test]
    fn an_owned_playlist_moves_where_the_provider_keeps_order() {
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), true, true), Reorder::On);
    }

    #[test]
    fn a_provider_without_playlist_writes_shows_the_read_only_state() {
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), false, true), Reorder::Unsupported);
        assert_eq!(
            Reorder::of(Some(&owned), false, false),
            Reorder::Unsupported
        );
    }

    #[test]
    fn a_followed_or_half_loaded_playlist_does_not_move() {
        let followed = playlist(false);
        assert_eq!(Reorder::of(Some(&followed), true, true), Reorder::Off);
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), true, false), Reorder::Off);
        assert_eq!(Reorder::of(None, true, true), Reorder::Off);

        let mut shared = playlist(false);
        shared.collaborative = true;
        assert_eq!(Reorder::of(Some(&shared), true, true), Reorder::On);
    }

    #[test]
    fn an_undone_removal_puts_rows_back_in_their_places() {
        let row = |name: &str| Track {
            id: Some(TrackId::from(name)),
            ..Default::default()
        };
        let names = |rows: &[Track]| -> Vec<String> {
            rows.iter()
                .filter_map(|row| row.id.as_ref().map(ToString::to_string))
                .collect()
        };
        let set = |ids: &[&str]| ids.iter().map(|&id| TrackId::from(id)).collect();
        let mut withheld = Withheld::default();
        let mut shown = Vec::new();
        let listed = ["a", "b", "c", "d", "e", "c"].map(row);
        withheld.keep_back(&mut shown, listed, &set(&["c"]));
        assert_eq!(names(&shown), ["a", "b", "d", "e"]);

        // a second removal while the toast is up, counted from the rows left by the first
        let rows = std::mem::take(&mut shown);
        withheld.keep_back(&mut shown, rows, &set(&["a", "e"]));
        assert_eq!(names(&shown), ["b", "d"]);

        // re-adding the first removed track alone puts it back among the rows still shown
        withheld.restore(&mut shown, &set(&["c"]));
        assert_eq!(names(&shown), ["b", "c", "d", "c"]);

        withheld.restore(&mut shown, &set(&["a", "e"]));
        assert_eq!(names(&shown), ["a", "b", "c", "d", "e", "c"]);
    }
}
