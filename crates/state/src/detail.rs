use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, Context, Entity, EventEmitter, Task};
use music::{
    Album, AlbumCatalogue, AlbumDetail, ArtistRef, Capabilities, Contributor, Playlist,
    PlaylistDetail, PlaylistPreview, ReleaseType, SavedArtist, Track,
};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::{
    Io, Library, LibraryEvent, Network, Origin, Outcome, Session, SessionEvent, SessionState, Shelf,
    MixedPlaylistEntry, Sonora, Toasts, join, mosaic,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Collection {
    Album,
    Playlist,
}

enum Loaded {
    Album(Arc<AlbumDetail>),
    Playlist(Arc<PlaylistDetail>),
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
    /// What a playlist page allows, from the playlist, what its provider can do and whether
    /// every page of it is loaded, since a move is counted against the whole playlist.
    pub fn of(playlist: Option<&Playlist>, capabilities: Capabilities, whole: bool) -> Self {
        let Some(playlist) = playlist else {
            return Self::Off;
        };
        if !playlist.owned && !playlist.collaborative {
            return Self::Off;
        }
        if playlist.read_only {
            return Self::Ruled;
        }
        match (capabilities.playlist_order, whole) {
            (false, _) => Self::Unsupported,
            (true, true) => Self::On,
            (true, false) => Self::Off,
        }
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
    /// The owner's name when the provider gives no id to link it to.
    pub owner_name: Option<String>,
    /// Zero when the provider does not report a count.
    pub track_count: u32,
    pub cover: Option<String>,
    /// Artwork already available while this page loads a better image.
    pub cover_preview: Option<String>,
}

/// Signals that a local album no longer has a page after the library changes
/// or that it never existed because the opened file is not in the library.
pub enum DetailEvent {
    AlbumGone(String),
}

pub struct Detail {
    id: Option<String>,
    header: Option<Header>,
    kind: Option<Collection>,
    album: Option<Album>,
    playlist: Option<Playlist>,
    /// Local entries for Sonora-owned mixed playlists, preserving duplicate tracks by entry ID.
    mixed_entries: Option<Vec<MixedPlaylistEntry>>,
    tracks: Vec<Track>,
    continuation: Option<String>,
    playlist_revision: Option<Vec<u8>>,
    also_like: Vec<Album>,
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
    /// Whether a load of the playlist was put off while its new order waits to be written, so it
    /// runs once the order is written.
    reload_after_order: bool,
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
                if !this.id.as_deref().is_some_and(music::is_local_id) {
                    this.clear();
                    cx.notify();
                }
            }
            SessionEvent::SignedIn => {
                if let (Some(kind), Some(id)) = (
                    this.kind,
                    this.id.clone().filter(|id| !music::is_local_id(id)),
                ) {
                    this.clear();
                    match kind {
                        Collection::Album => this.open_album(&id, cx),
                        Collection::Playlist => this.open_playlist(&id, cx),
                    }
                }
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline => {}
            SessionEvent::LocalChanged => {
                if let (Some(kind), Some(id)) = (
                    this.kind,
                    this.id.clone().filter(|id| music::is_local_id(id)),
                ) {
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
            LibraryEvent::PlaylistGone(id) if this.id.as_deref() == Some(id.as_str()) => {
                this.clear();
                cx.notify();
            }
            LibraryEvent::TrackAdded { playlist }
            | LibraryEvent::PlaylistChanged(playlist)
            | LibraryEvent::PlaylistChangedRemotely(playlist, _)
                if this.id.as_deref() == Some(playlist.as_str()) =>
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
                if this.id.as_deref() == Some(playlist.as_str())
                    && this.reload_after_order
                    && !library.read(cx).reordering(playlist) =>
            {
                this.load(Collection::Playlist, playlist.clone(), true, cx);
            }
            LibraryEvent::ReorderFailed(playlist)
                if this.id.as_deref() == Some(playlist.as_str()) =>
            {
                this.load(Collection::Playlist, playlist.clone(), false, cx);
            }
            LibraryEvent::TrackDropped { playlist, track }
                if this.id.as_deref() == Some(playlist.as_str()) =>
            {
                this.tracks
                    .retain(|shown| shown.id.as_deref() != Some(track.as_str()));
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
            if this.is_mixed_playlist() {
                let mixed = library.read(cx).mixed_playlists().unwrap_or_default()
                    .into_iter().find(|mixed| mixed.id == id);
                let Some(mixed) = mixed else {
                    return;
                };
                let entries = match library.read(cx).mixed_playlist_entries(&id) {
                    Ok(entries) => entries,
                    Err(error) => {
                        log::warn!("detail: cannot read mixed playlist entries for {id}: {error:#}");
                        return;
                    }
                };
                let entries_changed = this.mixed_entries.as_ref() != Some(&entries);
                // Reconcile additions, removals, and reordering in the active queue.
                // Do not sync the initial load: the queue was already initialized by playback.
                if entries_changed && this.mixed_entries.is_some() {
                    let tracks = entries.iter().map(|entry| entry.track.clone()).collect();
                    let origin = Origin::playlist(id.clone());
                    let playback = Sonora::global(cx).playback.clone();
                    playback.update(cx, |playback, cx| playback.sync_mixed_playlist(tracks, origin, cx));
                }
                let metadata_changed = this.playlist.as_ref().is_some_and(|playlist| {
                    playlist.name != mixed.name
                        || playlist.cover != mixed.cover
                        || playlist.modified_at != Some(mixed.modified_at)
                        || playlist.track_count != entries.len() as u32
                });
                if entries_changed || metadata_changed {
                    if entries_changed {
                        this.tracks = entries.iter()
                            .filter(|entry| !entry.track.id.as_deref().is_some_and(|id| library.read(cx).local_track_hidden(id)))
                            .map(|entry| entry.track.clone()).collect();
                        this.mixed_entries = Some(entries.clone());
                    }
                    if let Some(playlist) = this.playlist.as_mut() {
                        playlist.name = mixed.name;
                        playlist.track_count = entries.len() as u32;
                        playlist.modified_at = Some(mixed.modified_at);
                        playlist.cover = mixed.cover;
                        this.header = Some(playlist_header(playlist));
                    }
                    cx.notify();
                }
                return;
            }
            let Some(mut playlist) = library.read(cx).playlist(&id).cloned() else {
                return;
            };
            if playlist.cover.is_none() {
                playlist.cover = this.playlist.as_ref().and_then(|shown| shown.cover.clone());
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
            mixed_entries: None,
            tracks: Vec::new(),
            continuation: None,
            playlist_revision: None,
            also_like: Vec::new(),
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
            reload_after_order: false,
        }
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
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

    pub fn is_mixed_playlist(&self) -> bool {
        self.mixed_entries.is_some()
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
            && (self.is_mixed_playlist() || self.loaded)
            && !self.loading
            && !self.loading_more
            && self.continuation.is_none()
            && self.error.is_none()
    }

    /// Appends provider pages in sequence while keeping the first page immediately usable.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading_more {
            return;
        }
        let Some(continuation) = self.continuation.clone() else {
            return;
        };
        let Some(id) = self.id.as_deref() else {
            return;
        };
        let Some(catalog) = self.session.read(cx).catalog(id) else {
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
                        let offset = this.tracks.len() as u32;
                        this.tracks.extend(tracks.into_iter().enumerate().map(
                            |(index, mut track)| {
                                track.track_number = offset + index as u32 + 1;
                                track
                            },
                        ));
                        this.continuation = continuation;
                        if let Some(playlist) = this.playlist.as_mut()
                            && playlist.track_count < this.tracks.len() as u32
                        {
                            playlist.track_count = this.tracks.len() as u32;
                            this.header = Some(playlist_header(playlist));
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
        if self.is_mixed_playlist() {
            return if self.playlist_tracks_complete() { Reorder::On } else { Reorder::Off };
        }
        let Some(id) = self.id.as_deref() else {
            return Reorder::Off;
        };
        if self.kind != Some(Collection::Playlist) {
            return Reorder::Off;
        }
        let capabilities = self.session.read(cx).capabilities_of(Shelf::of(id));
        let offline = Network::lost(cx) && !music::is_local_id(id);
        let whole = self.playlist_tracks_complete() && !offline;
        Reorder::of(self.playlist.as_ref(), capabilities, whole)
    }

    /// Moves the playlist's row `from` to `to`, counted after the move, at once on the page,
    /// and answers whether it moved. The library writes the new order once the listener pauses,
    /// so several moves go to the provider as one change, and the page loads again if the
    /// provider refuses it. A page with a row that has no id cannot name what it shows, so it
    /// moves nothing.
    pub fn move_track(&mut self, from: usize, to: usize, cx: &mut Context<Self>) -> bool {
        let len = self.tracks.len();
        if self.reorder(cx) != Reorder::On || from >= len || to >= len || from == to {
            return false;
        }
        let Some(playlist_id) = self.id.clone() else {
            return false;
        };
        if let Some(entries) = self.mixed_entries.as_mut() {
            // Hidden tracks stay in the stored playlist, but drag indices refer only to
            // visible rows. Reorder the visible entry occurrences and put them back into
            // their visible slots, preserving hidden rows and duplicate entry identities.
            let mut entry_ids: Vec<String> = entries.iter().map(|entry| entry.entry_id.clone()).collect();
            let hidden = self.library.read(cx);
            let visible_ids: Vec<String> = entries.iter()
                .filter(|entry| !entry.track.id.as_deref().is_some_and(|id| hidden.local_track_hidden(id)))
                .map(|entry| entry.entry_id.clone())
                .collect();
            if from >= visible_ids.len() || to >= visible_ids.len() || from == to {
                return false;
            }
            let visible_set: HashSet<String> = visible_ids.iter().cloned().collect();
            let mut moved_visible = visible_ids;
            music::order::move_item(&mut moved_visible, from, to);
            let mut moved_iter = moved_visible.into_iter();
            for entry_id in &mut entry_ids {
                if visible_set.contains(entry_id) {
                    *entry_id = moved_iter.next().expect("visible entry count preserved");
                }
            }
            // The hidden-track lookup borrow ends here before we write the reordered entries.
            let reordered: Vec<MixedPlaylistEntry> = entry_ids.iter().filter_map(|id| {
                entries.iter().find(|entry| &entry.entry_id == id).cloned()
            }).collect();
            if reordered.len() != entries.len() {
                return false;
            }
            let write = self.library.update(cx, |library, cx| {
                let result = library.reorder_mixed_playlist(&playlist_id, &entry_ids);
                cx.notify();
                result
            });
            match write {
                Ok(()) => {}
                Err(error) => {
                    self.error = Some(format!("Unable to reorder mixed playlist: {error:#}"));
                    log::warn!("detail: mixed playlist reorder failed for {playlist_id}: {error:#}");
                    cx.notify();
                    return false;
                }
            }
            *entries = reordered;
            self.tracks = entries.iter()
                .filter(|entry| !entry.track.id.as_deref().is_some_and(|id| self.library.read(cx).local_track_hidden(id)))
                .map(|entry| entry.track.clone()).collect();
            cx.notify();
            return true;
        }
        let Some(seen) = self
            .tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<Option<Vec<String>>>()
        else {
            return false;
        };
        let mut wanted = seen.clone();
        music::order::move_item(&mut wanted, from, to);
        self.library.update(cx, |library, cx| {
            library.reorder_playlist(playlist_id, seen, wanted, cx);
        });
        music::order::move_item(&mut self.tracks, from, to);
        cx.notify();
        true
    }

    pub fn remove_from_playlist(&mut self, track_id: String, cx: &mut Context<Self>) {
        self.remove_tracks_from_playlist(vec![track_id], cx);
    }

    /// Takes every copy of the named tracks out of the playlist on the page. The library is
    /// told about each row the page shows of them, so its count and Undo cover every copy.
    pub fn remove_tracks_from_playlist(&mut self, track_ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(playlist_id) = self.id.clone() else {
            log::warn!("detail: cannot remove a track without a playlist");
            return;
        };
        if let Some(entries) = self.mixed_entries.as_mut() {
            let ids: HashSet<String> = track_ids.into_iter().collect();
            let remove: Vec<String> = entries.iter()
                .filter(|entry| entry.track.id.as_ref().is_some_and(|id| ids.contains(id)))
                .map(|entry| entry.entry_id.clone())
                .collect();
            let removal = self.library.update(cx, |library, cx| {
                let mut failed = Vec::new();
                for entry_id in &remove {
                    if let Err(error) = library.remove_mixed_playlist_entry(&playlist_id, entry_id) {
                        log::warn!("detail: failed to remove mixed playlist entry {entry_id}: {error:#}");
                        failed.push((entry_id.clone(), error.to_string()));
                    }
                }
                cx.notify();
                failed
            });
            let failed = removal;
            let failed_ids: HashSet<String> = failed.iter().map(|(entry_id, _)| entry_id.clone()).collect();
            let succeeded: HashSet<String> = remove.iter().filter(|entry_id| !failed_ids.contains(*entry_id)).cloned().collect();
            let removed_track_ids: Vec<String> = entries.iter()
                .filter(|entry| succeeded.contains(&entry.entry_id))
                .filter_map(|entry| entry.track.id.clone())
                .collect();
            let origin = Origin::playlist(playlist_id.clone());
            let playback = Sonora::global(cx).playback.clone();
            if !removed_track_ids.is_empty()
                && playback.read(cx).playing_from(&origin, cx).is_some()
            {
                playback.update(cx, |playback, cx| playback.remove_from_queue(&removed_track_ids, cx));
            }
            entries.retain(|entry| !succeeded.contains(&entry.entry_id));
            if !failed.is_empty() {
                self.error = Some(format!("Could not remove {} mixed playlist entr{}: {}", failed.len(), if failed.len() == 1 { "y" } else { "ies" }, failed[0].1));
            }
            self.tracks = entries.iter()
                .filter(|entry| !entry.track.id.as_deref().is_some_and(|id| self.library.read(cx).local_track_hidden(id)))
                .map(|entry| entry.track.clone()).collect();
            if let Some(playlist) = self.playlist.as_mut() {
                playlist.track_count = self.tracks.len() as u32;
                self.header = Some(playlist_header(playlist));
            }
            cx.notify();
            return;
        }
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
        let named: HashSet<&str> = track_ids.iter().map(String::as_str).collect();
        let mut rows: Vec<String> = self
            .tracks
            .iter()
            .filter_map(|track| track.id.clone())
            .filter(|id| named.contains(id.as_str()))
            .collect();
        let mut counted: HashSet<String> = rows.iter().cloned().collect();
        let unseen: Vec<String> = track_ids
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
        if self.is_mixed_playlist() {
            self.refresh(cx);
            return;
        }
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
        if self.is_mixed_playlist() {
            // Mixed playlists are local snapshots. Re-read the saved definition and entries
            // directly so the detail observer rebuilds the header, duration, and track rows.
            self.clear();
            self.open_playlist(&id, cx);
            cx.notify();
            return;
        }
        self.clear();
        self.id = Some(id.clone());
        self.kind = Some(kind);
        self.load(kind, id, true, cx);
    }

    pub fn open_album(&mut self, id: &str, cx: &mut Context<Self>) {
        let library = self.library.read(cx);
        let known = library.album(id).cloned();
        let header = known.as_ref().map(album_header);
        if self.open(Collection::Album, id, header, cx) && !self.loaded {
            self.album = known;
        }
    }

    pub fn open_playlist(&mut self, id: &str, cx: &mut Context<Self>) {
        if id.starts_with("sonora-mixed-") {
            if self.shows(Collection::Playlist, id) {
                return;
            }
            self.clear();
            self.id = Some(id.to_owned());
            self.kind = Some(Collection::Playlist);
            let mixed = match self.library.read(cx).mixed_playlists() {
                Ok(playlists) => playlists,
                Err(error) => {
                    self.error = Some(format!("Unable to read mixed playlists: {error:#}"));
                    cx.notify();
                    return;
                }
            };
            let Some(mixed) = mixed.into_iter().find(|playlist| playlist.id == id) else {
                self.error = Some("Mixed playlist not found".to_owned());
                cx.notify();
                return;
            };
            let entries = match self.library.read(cx).mixed_playlist_entries(id) {
                Ok(entries) => entries,
                Err(error) => {
                    self.error = Some(format!("Unable to read mixed playlist entries: {error:#}"));
                    cx.notify();
                    return;
                }
            };
            let profile = match self.session.read(cx).state() {
                SessionState::SignedIn(profile) => Some(profile),
                _ => None,
            };
            let playlist = Playlist {
                id: mixed.id.clone(),
                name: mixed.name,
                owner: profile.as_ref().map(|profile| profile.display_name.clone()).unwrap_or_default(),
                owner_id: profile.as_ref().map(|profile| profile.id.clone()).unwrap_or_default(),
                owned: true,
                collaborative: false,
                blend: false,
                public: false,
                cover: mixed.cover,
                track_count: entries.len() as u32,
                modified_at: Some(mixed.modified_at),
                read_only: false,
                revision: None,
            };
            self.header = Some(playlist_header(&playlist));
            self.playlist = Some(playlist);
            self.tracks = entries.iter()
                .filter(|entry| !entry.track.id.as_deref().is_some_and(|id| self.library.read(cx).local_track_hidden(id)))
                .map(|entry| entry.track.clone()).collect();
            self.mixed_entries = Some(entries);
            self.loaded = true;
            self.loading = false;
            self.loading_more = false;
            self.continuation = None;
            cx.notify();
            return;
        }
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
        self.mixed_entries = None;
    }

    fn open(
        &mut self,
        kind: Collection,
        id: &str,
        known: Option<Header>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.shows(kind, id) {
            return false;
        }

        self.clear();
        self.id = Some(id.to_owned());
        self.kind = Some(kind);
        self.header = known;
        // a kept or cached copy holds the order from before moves still on their way
        self.reload_after_order = self.library.read(cx).reordering(id);

        // With no network, or none allowed, a downloaded page opens from its kept copy.
        let offline = Network::lost(cx) && !music::is_local_id(id);
        let catalog = self.session.read(cx).catalog(id).filter(|_| !offline);
        let Some(catalog) = catalog else {
            if let Some(kept) = kept(kind, id, cx) {
                self.adopt(kept, cx);
            } else if music::is_local_id(id) {
                // No local library exists at all, so the page can never come.
                self.clear();
                cx.emit(DetailEvent::AlbumGone(id.to_owned()));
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
            Collection::Album => catalog.peek_album(id).map(Loaded::Album),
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
    fn load(&mut self, kind: Collection, id: String, fresh: bool, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(&id) else {
            cx.notify();
            return;
        };
        self.task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.loading_more = false;
        self.reload_after_order = self.library.read(cx).reordering(&id);

        self.loading = true;
        self.error = None;
        cx.notify();

        let local = music::is_local_id(&id)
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
                            catalog.invalidate_album(&id).await;
                            catalog.invalidate_album_catalogue(&id).await;
                        }
                        catalog.album(&id).await.map(Loaded::Album).map(Some)
                    }
                    Collection::Playlist => {
                        let detail = match preview {
                            Some(out) => catalog.playlist_with_preview(&id, out).await?,
                            None => catalog.playlist(&id).await?,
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
                    Ok(Some(detail)) => this.adopt(detail, cx),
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
            if playlist.cover.is_none() {
                playlist.cover = self.known_mosaic(&playlist, cx);
            }
            self.header = Some(playlist_header(&playlist));
            self.playlist = Some(playlist);
        }
        self.tracks.extend(batch.tracks);
        cx.notify();
    }

    fn known_mosaic(&self, playlist: &Playlist, cx: &Context<Self>) -> Option<String> {
        self.library
            .read(cx)
            .playlist(&playlist.id)
            .and_then(|known| known.cover.clone())
            .or_else(|| mosaic::cached(&playlist.id, playlist.track_count))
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
            let built =
                join(io.spawn(async move { mosaic::build(http, &id, stamp, covers).await })).await;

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

    fn shows(&self, kind: Collection, id: &str) -> bool {
        let same = self.kind == Some(kind) && self.id.as_deref() == Some(id);
        same && (self.loading || self.loaded)
    }

    fn adopt(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        match loaded {
            Loaded::Album(detail) => {
                let mut header = album_header(&detail.album);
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
                            .as_deref()
                            .is_some_and(|id| self.library.read(cx).local_track_hidden(id))
                    })
                    .cloned()
                    .collect();
                self.continuation = None;
                self.fill(cx);
            }
            Loaded::Playlist(detail) => {
                let mut playlist = detail.playlist.clone();
                if playlist.cover.is_none() {
                    playlist.cover = self.known_mosaic(&playlist, cx);
                }
                if playlist.cover.is_none() {
                    self.paint_mosaic(&playlist, &detail.tracks, cx);
                }
                self.header = Some(playlist_header(&playlist));
                self.playlist = Some(playlist);
                self.tracks = detail.tracks.clone();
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
        self.id = None;
        self.header = None;
        self.kind = None;
        self.album = None;
        self.playlist = None;
        self.mixed_entries = None;
        self.tracks.clear();
        self.continuation = None;
        self.playlist_revision = None;
        self.also_like.clear();
        self.similar.clear();
        self.loading = false;
        self.loading_more = false;
        self.loaded = false;
        self.filling = false;
        self.error = None;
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
        let Some(catalog) = self.session.read(cx).catalog(&id) else {
            return;
        };
        if let Some(catalogue) = catalog.peek_album_catalogue(&id) {
            self.absorb(&catalogue);
            return;
        }

        self.filling = true;
        let request = self.io.spawn({
            let id = id.clone();
            async move { catalog.album_catalogue(&id, artist.as_deref()).await }
        });
        self.filling_request = Some(request.abort_handle());
        self.fill = Some(cx.spawn(async move |this, cx| {
            let filled = join(request).await;

            this.update(cx, |this, cx| {
                if this.id.as_deref() != Some(id.as_str()) {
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
        owner_name,
        track_count: playlist.track_count,
        cover: playlist.cover.clone(),
        cover_preview: None,
    }
}

/// The downloaded copy of an album or playlist, which stands in for its page while the provider
/// is out of reach.
fn kept(kind: Collection, id: &str, cx: &App) -> Option<Loaded> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(owned: bool) -> Playlist {
        Playlist {
            revision: None,
            id: "p".into(),
            name: "Mix".into(),
            owner: String::new(),
            owner_id: String::new(),
            owned,
            collaborative: false,
            blend: false,
            public: false,
            cover: None,
            track_count: 3,
            modified_at: None,
            read_only: false,
        }
    }

    fn ordering(playlist_order: bool) -> Capabilities {
        Capabilities {
            playlist_order,
            ..Capabilities::ALL
        }
    }

    #[test]
    fn an_owned_playlist_moves_where_the_provider_keeps_order() {
        let owned = playlist(true);
        assert_eq!(Reorder::of(Some(&owned), ordering(true), true), Reorder::On);
    }

    #[test]
    fn a_provider_without_playlist_writes_shows_the_read_only_state() {
        let owned = playlist(true);
        assert_eq!(
            Reorder::of(Some(&owned), ordering(false), true),
            Reorder::Unsupported
        );
        assert_eq!(
            Reorder::of(Some(&owned), Capabilities::NONE, false),
            Reorder::Unsupported
        );
    }

    #[test]
    fn a_followed_or_half_loaded_playlist_does_not_move() {
        let followed = playlist(false);
        assert_eq!(
            Reorder::of(Some(&followed), ordering(true), true),
            Reorder::Off
        );
        let owned = playlist(true);
        assert_eq!(
            Reorder::of(Some(&owned), ordering(true), false),
            Reorder::Off
        );
        assert_eq!(Reorder::of(None, ordering(true), true), Reorder::Off);

        let mut shared = playlist(false);
        shared.collaborative = true;
        assert_eq!(
            Reorder::of(Some(&shared), ordering(true), true),
            Reorder::On
        );
    }
}
