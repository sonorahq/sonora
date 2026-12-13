use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::accesskit::{Role, Toggled};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable as _, Global, KeyDownEvent,
    PathPromptOptions, Pixels, Point, Render, ScrollHandle, SharedString, Task, Window, div, px,
};
use i18n::t;
use music::features::{FixedCovers, FolderEdits, PlaylistCovers};
use music::{CoverOrigin, Filed, ItemId, Playlist, Track, TrackId};
use state::{
    Addition, CoverEdit, Leaving, Outcome, PickedCover, Search, SessionEvent, Shelf, Sonora,
    Toasts, cover_problem,
};
use ui::{
    ActiveTheme as _, Artwork, Button, Checkbox, FORM_CONTEXT, Field, Form, Input, Label, Modal,
    ModalFocus, NextField, PinKind, PreviousField, Scrollbar, Scroller, Spinner, Submit, TabBar,
    Text, clock, step_focus, tabular,
};

use crate::shared::overlay::Overlay;
use crate::shared::text::{fold, holds};

/// Maximum number of song candidates shown in the create-playlist song picker.
const MAX_CANDIDATES: usize = 50;
/// Height of the scrollable song picker list in the create-playlist dialog.
const SONG_LIST_HEIGHT: Pixels = px(196.);
/// Maximum height of the selected-songs chip container before it scrolls.
const SELECTED_CHIPS_MAX_HEIGHT: Pixels = px(72.);

#[derive(Clone)]
pub(crate) enum Edit {
    Create {
        addition: Addition,
        shelf: Shelf,
    },
    /// The name and the cover of an owned playlist.
    Details(Playlist),
    Delete(Playlist),
    Again {
        playlist: Playlist,
        track: TrackId,
        leaving: Option<Leaving>,
    },
    /// A new playlist folder on `shelf`, inside `parent` or at the top level, with `filing`
    /// moved into it once it is made.
    CreateFolder {
        shelf: Shelf,
        parent: Option<ItemId>,
        filing: Option<Filed>,
    },
    RenameFolder {
        id: ItemId,
        name: String,
    },
    DeleteFolder {
        id: ItemId,
        name: String,
    },
}

impl Edit {
    fn title(&self) -> SharedString {
        match self {
            Self::Create { .. } => t!("playlist-create-title"),
            Self::Details(_) => t!("playlist-edit-title"),
            Self::Delete(_) => t!("playlist-delete-title"),
            Self::Again { .. } => t!("playlist-again-title"),
            Self::CreateFolder { .. } => t!("folder-create-title"),
            Self::RenameFolder { .. } => t!("folder-rename-title"),
            Self::DeleteFolder { .. } => t!("folder-delete-title"),
        }
    }

    /// The question under the title of a dialog that only asks to go ahead.
    fn detail(&self) -> Option<SharedString> {
        match self {
            Self::Delete(playlist) => Some(t!("confirm-delete-named", name = &playlist.name)),
            Self::Again { playlist, .. } => {
                Some(t!("playlist-again-confirm", name = &playlist.name))
            }
            Self::DeleteFolder { name, .. } => Some(t!("folder-delete-confirm", name = name)),
            _ => None,
        }
    }

    /// The name the field starts with and the Fluent key of its hint.
    fn name(&self) -> (String, &'static str) {
        match self {
            Self::Details(playlist) => (playlist.name.clone(), "playlist-name-placeholder"),
            Self::CreateFolder { .. } => (String::new(), "folder-name-placeholder"),
            Self::RenameFolder { name, .. } => (name.clone(), "folder-name-placeholder"),
            _ => (String::new(), "playlist-name-placeholder"),
        }
    }

    /// Whether the dialog only asks to go ahead, with no field to fill.
    fn plain(&self) -> bool {
        matches!(
            self,
            Self::Delete(_) | Self::Again { .. } | Self::DeleteFolder { .. }
        )
    }

    fn deletes(&self) -> bool {
        matches!(self, Self::Delete(_) | Self::DeleteFolder { .. })
    }

    fn confirm(&self) -> SharedString {
        match self {
            Self::Again { .. } => t!("playlist-again-add"),
            _ if self.deletes() => t!("common-delete"),
            _ => t!("common-save"),
        }
    }
}

/// Reason a playlist name cannot be saved yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameProblem {
    Missing,
    Duplicate,
}

impl NameProblem {
    fn label(self) -> SharedString {
        match self {
            Self::Missing => t!("playlist-name-missing"),
            Self::Duplicate => t!("playlist-name-duplicate"),
        }
    }
}

/// Tracks the in-progress cover edit alongside a generation counter so a slow or cancelled file
/// prompt or validation check cannot apply after closing, cancelling, removing, or reopening.
#[derive(Debug)]
struct CoverPicker {
    cover: CoverEdit,
    picking: Option<u64>,
    next_generation: u64,
}

impl Default for CoverPicker {
    fn default() -> Self {
        Self {
            cover: CoverEdit::Keep,
            picking: None,
            next_generation: 0,
        }
    }
}

impl CoverPicker {
    fn is_picking(&self) -> bool {
        self.picking.is_some()
    }

    fn cover(&self) -> &CoverEdit {
        &self.cover
    }

    fn take_cover(&mut self) -> CoverEdit {
        std::mem::replace(&mut self.cover, CoverEdit::Keep)
    }

    fn start(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        self.picking = Some(generation);
        generation
    }

    fn finish(
        &mut self,
        generation: u64,
        outcome: Option<(PathBuf, Result<Vec<u8>, music::cover::Unusable>)>,
    ) -> Option<music::cover::Unusable> {
        if self.picking != Some(generation) {
            return None;
        }
        self.picking = None;
        match outcome {
            Some((path, Ok(bytes))) => {
                self.cover = CoverEdit::Replace(PickedCover {
                    path,
                    bytes: bytes.into(),
                });
                None
            }
            Some((_, Err(unusable))) => Some(unusable),
            None => None,
        }
    }

    fn cancel(&mut self) -> bool {
        self.picking.take().is_some()
    }

    fn remove(&mut self, removable: bool) {
        self.picking = None;
        self.cover = match removable {
            true => CoverEdit::Remove,
            false => CoverEdit::Keep,
        };
    }

    fn clear_for_shelf(&mut self, supports_covers: bool) {
        if !supports_covers {
            self.picking = None;
            self.cover = CoverEdit::Keep;
        }
    }

    fn reset(&mut self) {
        self.picking = None;
        self.cover = CoverEdit::Keep;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StreamingAccount {
    slug: &'static str,
    own_id: Option<String>,
}

fn streaming_account(cx: &App) -> Option<StreamingAccount> {
    let session = Sonora::global(cx).session.read(cx);
    if !session.authenticated() || session.local_only() {
        return None;
    }
    Some(StreamingAccount {
        slug: session.provider_slug()?,
        own_id: session.own_id().map(str::to_owned),
    })
}

pub(crate) struct PlaylistEditor {
    edit: Option<Edit>,
    name: Entity<Input>,
    /// What saving does to the cover and whether an async cover pick/check is running.
    picker: CoverPicker,
    picking_task: Option<Task<()>>,
    /// Whether Save was pressed while the playlist name was missing or a duplicate.
    tried: bool,
    song_query: Entity<Input>,
    song_search: Option<Entity<Search>>,
    song_scrollbar: Entity<Scrollbar>,
    chips_scroll: ScrollHandle,
    picked_tracks: Vec<Track>,
    streaming_account: Option<StreamingAccount>,
    focus: ModalFocus,
    shelf_focuses: [FocusHandle; 2],
    cover_focus: FocusHandle,
    remove_cover_focus: FocusHandle,
    chip_focuses: HashMap<TrackId, FocusHandle>,
    song_row_focuses: HashMap<TrackId, FocusHandle>,
    song_row_order: Vec<TrackId>,
    focused_song: Option<TrackId>,
    import_focuses: [FocusHandle; 2],
    cancel_focus: FocusHandle,
    apply_focus: FocusHandle,
    tab_order: Vec<FocusHandle>,
}

struct Installed(Entity<PlaylistEditor>);

impl Global for Installed {}

impl PlaylistEditor {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let editor = cx.new(|cx| {
                let id = cx.entity_id();
                let name = cx.new(|cx| Input::new("playlist-name-placeholder", cx));
                let song_query = cx.new(|cx| {
                    Input::new("playlist-songs-search", cx)
                        .icon("icons/search.svg")
                        .compact()
                        .clearable()
                });
                let song_scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id));

                cx.observe(&name, |_, _, cx| cx.notify()).detach();
                cx.observe(&song_query, |this: &mut Self, input, cx| {
                    let query = input.read(cx).text().to_owned();
                    this.song_scrollbar
                        .read(cx)
                        .scroll()
                        .set_offset(Point::default());
                    if let (Some(Edit::Create { shelf, .. }), Some(search)) =
                        (&this.edit, &this.song_search)
                        && cx
                            .try_global::<Sonora>()
                            .is_some_and(|sonora| sonora.session.read(cx).primary_shelf() == *shelf)
                    {
                        search.update(cx, |search, cx| search.ask(&query, cx));
                    }
                    cx.notify();
                })
                .detach();
                if let Some(sonora) = cx.try_global::<Sonora>() {
                    let library = sonora.library.clone();
                    let session = sonora.session.clone();
                    cx.observe(&library, |_, _, cx| cx.notify()).detach();
                    cx.subscribe(&session, |this: &mut Self, _, event, cx| match event {
                        SessionEvent::SignedIn
                        | SessionEvent::SignedOut
                        | SessionEvent::Reconnected
                        | SessionEvent::LocalChanged => this.handle_session_change(cx),
                        SessionEvent::WentOffline => cx.notify(),
                    })
                    .detach();
                }

                Self {
                    edit: None,
                    name,
                    picker: CoverPicker::default(),
                    picking_task: None,
                    tried: false,
                    song_query,
                    song_search: None,
                    song_scrollbar,
                    chips_scroll: ScrollHandle::new(),
                    picked_tracks: Vec::new(),
                    streaming_account: None,
                    focus: ModalFocus::new(cx),
                    shelf_focuses: [cx.focus_handle(), cx.focus_handle()],
                    cover_focus: cx.focus_handle(),
                    remove_cover_focus: cx.focus_handle(),
                    chip_focuses: HashMap::new(),
                    song_row_focuses: HashMap::new(),
                    song_row_order: Vec::new(),
                    focused_song: None,
                    import_focuses: [cx.focus_handle(), cx.focus_handle()],
                    cancel_focus: cx.focus_handle(),
                    apply_focus: cx.focus_handle(),
                    tab_order: Vec::new(),
                }
            });
            cx.set_global(Installed(editor));
        }
        cx.global::<Installed>().0.clone()
    }

    pub fn open(edit: Edit, window: &mut Window, cx: &mut App) {
        let editor = Self::entity(cx);
        editor.update(cx, |this, cx| this.show(edit, window, cx));
    }

    fn ensure_song_search(&mut self, cx: &mut Context<Self>) {
        if self.song_search.is_some() {
            return;
        }
        let Some(sonora) = cx.try_global::<Sonora>() else {
            return;
        };
        let session = sonora.session.clone();
        let library = sonora.library.clone();
        let stations = sonora.radio_stations.clone();
        let io = state::Io::global(cx);
        let search = cx.new(|cx| Search::new(session, library, stations, io, cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        self.song_search = Some(search);
    }

    fn show(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let (name, hint) = edit.name();
        self.picker.reset();
        self.picking_task = None;
        self.tried = false;
        self.picked_tracks.clear();
        self.streaming_account = cx
            .try_global::<Sonora>()
            .and_then(|_| streaming_account(cx));
        self.chip_focuses.clear();
        self.song_row_focuses.clear();
        self.song_row_order.clear();
        self.focused_song = None;
        self.song_scrollbar
            .read(cx)
            .scroll()
            .set_offset(Point::default());
        self.chips_scroll.set_offset(Point::default());
        if matches!(edit, Edit::Create { .. }) {
            self.ensure_song_search(cx);
        }
        if let Some(search) = &self.song_search {
            search.update(cx, |search, cx| search.ask("", cx));
        }
        self.song_query
            .update(cx, |input, cx| input.set_text("", cx));
        self.name.update(cx, |input, cx| {
            input.set_text(name, cx);
            input.set_hint(hint, cx);
        });
        match edit.plain() {
            true => self.focus.take_own(window, cx),
            false => {
                let target = self.name.read(cx).focus_handle(cx);
                self.focus.take(&target, window, cx);
            }
        }
        self.edit = Some(edit);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        self.picker.reset();
        self.picking_task = None;
        self.tried = false;
        self.picked_tracks.clear();
        self.streaming_account = None;
        self.chip_focuses.clear();
        self.song_row_focuses.clear();
        self.song_row_order.clear();
        self.focused_song = None;
        self.chips_scroll.set_offset(Point::default());
        self.focus.release(window, cx);
        cx.notify();
    }

    /// Asks for a picture and shows it in the preview once it passes a quick check. A file
    /// that fails says why in a toast and leaves the cover as it was.
    fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let generation = self.picker.start();
        self.picking_task = Some(cx.spawn(async move |this, cx| {
            let path = receiver
                .await
                .ok()
                .and_then(|res| res.ok())
                .flatten()
                .and_then(|paths| paths.into_iter().next());
            let checked = match path {
                Some(path) => {
                    let result = cx
                        .background_spawn({
                            let path = path.clone();
                            async move { music::cover::read_file(&path) }
                        })
                        .await;
                    Some((path, result))
                }
                None => None,
            };
            this.update(cx, |this, cx| {
                if let Some(unusable) = this.picker.finish(generation, checked) {
                    Toasts::show(Outcome::Failed, cover_problem(unusable), cx);
                }
                if !this.picker.is_picking() {
                    this.picking_task = None;
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose_shelf(&mut self, chosen: Shelf, cx: &mut Context<Self>) {
        if let Some(Edit::Create { shelf, .. }) = &mut self.edit {
            *shelf = chosen;
            retain_shelf(&mut self.picked_tracks, chosen);
            let supports_covers = Sonora::global(cx)
                .session
                .read(cx)
                .features_of(chosen)
                .has::<dyn PlaylistCovers>();
            self.picker.clear_for_shelf(supports_covers);
            if !self.picker.is_picking() {
                self.picking_task = None;
            }
            self.song_scrollbar
                .read(cx)
                .scroll()
                .set_offset(Point::default());
            let query = self.song_query.read(cx).text().to_owned();
            if let Some(search) = &self.song_search
                && Sonora::global(cx).session.read(cx).primary_shelf() == chosen
            {
                search.update(cx, |search, cx| search.ask(&query, cx));
            }
            cx.notify();
        }
    }

    fn sync_chip_focuses(&mut self) {
        let picked_ids: HashSet<TrackId> = self
            .picked_tracks
            .iter()
            .filter_map(|track| track.id.clone())
            .collect();
        self.chip_focuses.retain(|id, _| picked_ids.contains(id));
    }

    fn handle_session_change(&mut self, cx: &mut Context<Self>) {
        let current = streaming_account(cx);
        if current != self.streaming_account {
            self.streaming_account = current;
            if matches!(self.edit, Some(Edit::Create { .. }))
                && invalidate_streaming_picks(&mut self.picked_tracks)
            {
                self.sync_chip_focuses();
                Toasts::show(Outcome::Failed, "toast-playlist-picks-cleared", cx);
            }
        }
        if let (Some(Edit::Create { addition, shelf }), Some(search)) =
            (&self.edit, &self.song_search)
            && addition.is_empty()
        {
            let session = Sonora::global(cx).session.read(cx);
            let query = self.song_query.read(cx).text().to_owned();
            if !query.trim().is_empty()
                && session.primary_shelf() == *shelf
                && session.client_of(*shelf).is_some()
            {
                search.update(cx, |search, cx| search.ask(&query, cx));
            }
        }
        cx.notify();
    }

    fn toggle_track(&mut self, track: Track, cx: &mut Context<Self>) {
        if let Some(id) = track.id.clone() {
            self.focused_song = Some(id);
        }
        toggle_picked(&mut self.picked_tracks, track);
        self.sync_chip_focuses();
        cx.notify();
    }

    fn remove_picked_track(
        &mut self,
        id: &TrackId,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self
            .picked_tracks
            .iter()
            .position(|track| track.id.as_ref() == Some(id))
        else {
            return;
        };
        self.picked_tracks.remove(pos);
        self.chip_focuses.remove(id);
        if let Some(window) = window {
            let next_pos = (pos < self.picked_tracks.len())
                .then_some(pos)
                .or_else(|| pos.checked_sub(1));
            let next_chip = next_pos.and_then(|i| {
                self.picked_tracks
                    .get(i)
                    .and_then(|track| track.id.as_ref())
                    .and_then(|next_id| self.chip_focuses.get(next_id))
                    .map(|focus| (i, focus.clone()))
            });
            match next_chip {
                Some((index, next_focus)) => {
                    window.focus(&next_focus, cx);
                    self.chips_scroll.scroll_to_item(index);
                }
                None => {
                    let query_focus = self.song_query.read(cx).focus_handle(cx);
                    window.focus(&query_focus, cx);
                }
            }
        }
        cx.notify();
    }

    /// Cancels an in-flight cover prompt or file check so the user can pick again or save.
    fn cancel_cover_pick(&mut self, cx: &mut Context<Self>) {
        self.picker.cancel();
        self.picking_task = None;
        cx.notify();
    }

    /// Takes the cover off on saving, or only drops the picked picture when the playlist shows
    /// the provider's own cover, since there is nothing of the listener's to take off then.
    fn remove_cover(&mut self, origin: Option<&CoverOrigin>, cx: &mut Context<Self>) {
        self.picker
            .remove(origin.is_some_and(CoverOrigin::removable));
        self.picking_task = None;
        cx.notify();
    }

    /// The cover the preview shows for `playlist` as the library knows it now: the picked file,
    /// the cover the playlist falls back to once its own is removed, and otherwise its current
    /// cover. A fallback the provider only reveals on saving shows as no cover.
    fn preview(&self, playlist: Option<&Playlist>) -> Option<SharedString> {
        match (
            self.picker.cover(),
            playlist.map(|playlist| (&playlist.cover_origin, &playlist.cover)),
        ) {
            (CoverEdit::Replace(picked), _) => {
                Some(format!("file://{}", picked.path.display()).into())
            }
            (CoverEdit::Remove, Some((CoverOrigin::Own { fallback }, _))) => {
                fallback.clone().map(Into::into)
            }
            (CoverEdit::Remove, _) => None,
            (CoverEdit::Keep, Some((_, cover))) => cover.clone().map(Into::into),
            (CoverEdit::Keep, None) => None,
        }
    }

    fn name_problem(&self, cx: &App) -> Option<NameProblem> {
        let name = self.name.read(cx).text();
        let (shelf, exclude) = match &self.edit {
            Some(Edit::Create { shelf, .. }) => (*shelf, None),
            Some(Edit::Details(playlist)) => {
                if name.trim() == playlist.name.trim() {
                    return None;
                }
                (Shelf::of(&playlist.id), Some(&playlist.id))
            }
            _ => return None,
        };
        let library = Sonora::global(cx).library.read(cx);
        validate_playlist_name(name, library.state(shelf).playlists(), exclude)
    }

    fn can_apply(&self, cx: &App) -> bool {
        if self.picker.is_picking() {
            return false;
        }
        if let Some(Edit::Create { shelf, .. }) = &self.edit
            && Sonora::global(cx)
                .library
                .read(cx)
                .state(*shelf)
                .ready()
                .is_none()
        {
            return false;
        }
        true
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_apply(cx) {
            return;
        }
        let name = self.name.read(cx).text().trim().to_owned();
        if self.name_problem(cx).is_some() {
            self.tried = true;
            self.name.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        if matches!(&self.edit, Some(Edit::Create { .. })) {
            let current = streaming_account(cx);
            if current != self.streaming_account {
                self.streaming_account = current;
                if invalidate_streaming_picks(&mut self.picked_tracks) {
                    self.sync_chip_focuses();
                    Toasts::show(Outcome::Failed, "toast-playlist-picks-cleared", cx);
                    cx.notify();
                    return;
                }
            }
        }
        let Some(edit) = self.edit.take() else {
            return;
        };
        self.focus.release(window, cx);
        let library = Sonora::global(cx).library.clone();

        match edit {
            Edit::Create { addition, shelf } if !name.is_empty() => {
                let addition = match addition {
                    Addition::Tracks(mut ids) => {
                        merge_picked_tracks(&mut ids, self.picked_tracks.drain(..));
                        Addition::Tracks(ids)
                    }
                    other => other,
                };
                let covers = Sonora::global(cx)
                    .session
                    .read(cx)
                    .features_of(shelf)
                    .has::<dyn PlaylistCovers>();
                let cover = match self.picker.take_cover() {
                    CoverEdit::Replace(picked) if covers => Some(picked),
                    _ => None,
                };
                library.update(cx, |library, cx| {
                    library.create_playlist(name, addition, cover, shelf, cx);
                })
            }
            Edit::Details(playlist) => {
                let renamed = (!name.is_empty() && name != playlist.name.trim()).then_some(name);
                let cover = self.picker.take_cover();
                library.update(cx, |library, cx| {
                    library.edit_playlist(playlist.id, renamed, cover, cx);
                })
            }
            Edit::Delete(playlist) => library.update(cx, |library, cx| {
                library.delete_playlist(playlist.id, cx);
            }),
            Edit::Again {
                playlist,
                track,
                leaving,
            } => library.update(cx, |library, cx| match leaving {
                Some(leaving) => library.move_to_playlist(playlist.id, track, leaving, cx),
                None => library.add_to_playlist(playlist.id, track, cx),
            }),
            Edit::CreateFolder {
                shelf,
                parent,
                filing,
            } if !name.is_empty() => library.update(cx, |library, cx| {
                library.create_folder(shelf, name, parent, filing, cx);
            }),
            Edit::RenameFolder { id, name: was } if !name.is_empty() && name != was => {
                library.update(cx, |library, cx| library.rename_folder(id, name, cx))
            }
            Edit::DeleteFolder { id, .. } => {
                library.update(cx, |library, cx| library.delete_folder(id, cx))
            }
            _ => {}
        }
        self.tried = false;
        self.picked_tracks.clear();
        self.streaming_account = None;
        self.chip_focuses.clear();
        self.song_row_focuses.clear();
        self.song_row_order.clear();
        self.focused_song = None;
        self.chips_scroll.set_offset(Point::default());
        cx.notify();
    }
}

impl PlaylistEditor {
    fn step_modal_focus(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        step_focus(&self.tab_order, by, window, cx);
        if let Some(index) = self.picked_tracks.iter().position(|track| {
            track
                .id
                .as_ref()
                .and_then(|id| self.chip_focuses.get(id))
                .is_some_and(|focus| focus.is_focused(window))
        }) {
            self.chips_scroll.scroll_to_item(index);
        }
        if let Some((index, id)) = self.song_row_order.iter().enumerate().find(|(_, id)| {
            self.song_row_focuses
                .get(id)
                .is_some_and(|focus| focus.is_focused(window))
        }) {
            self.focused_song = Some(id.clone());
            self.song_scrollbar.read(cx).scroll().scroll_to_item(index);
        }
    }

    fn step_song_list(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let query_focus = self.song_query.read(cx).focus_handle(cx);
        let row_count = self.song_row_order.len();
        if query_focus.is_focused(window) {
            if by > 0
                && let Some(first_id) = self.song_row_order.first()
                && let Some(handle) = self.song_row_focuses.get(first_id)
            {
                self.focused_song = Some(first_id.clone());
                window.focus(handle, cx);
                self.song_scrollbar.read(cx).scroll().scroll_to_item(0);
                return true;
            }
            return false;
        }
        let Some(at) = self.song_row_order.iter().position(|id| {
            self.song_row_focuses
                .get(id)
                .is_some_and(|focus| focus.is_focused(window))
        }) else {
            return false;
        };
        if by > 0 {
            if at + 1 < row_count
                && let Some(next_id) = self.song_row_order.get(at + 1)
                && let Some(handle) = self.song_row_focuses.get(next_id)
            {
                self.focused_song = Some(next_id.clone());
                window.focus(handle, cx);
                self.song_scrollbar.read(cx).scroll().scroll_to_item(at + 1);
            }
            return true;
        }
        if at > 0
            && let Some(prev_id) = self.song_row_order.get(at - 1)
            && let Some(handle) = self.song_row_focuses.get(prev_id)
        {
            self.focused_song = Some(prev_id.clone());
            window.focus(handle, cx);
            self.song_scrollbar.read(cx).scroll().scroll_to_item(at - 1);
        } else {
            self.focused_song = None;
            window.focus(&query_focus, cx);
        }
        true
    }

    /// The playlist's name as a form of one field. Enter and Escape go on to the dialog around it,
    /// while `placed` lets Tab move across the rest of the dialog rather than wrapping on the
    /// name alone.
    fn name_form(&self, validate: bool, placed: &[FocusHandle], cx: &App) -> Form {
        let error = match validate && self.tried {
            true => self.name_problem(cx).map(NameProblem::label),
            false => None,
        };
        Form::new("playlist-name-form")
            .field(Field::new(&self.name, cx).error(error))
            .placed(placed.iter().cloned())
    }

    fn cover_controls(
        &self,
        shelf: Shelf,
        playlist: Option<&Playlist>,
        cx: &App,
    ) -> (bool, bool, Option<CoverOrigin>) {
        let features = Sonora::global(cx).session.read(cx).features_of(shelf);
        let covers = features.has::<dyn PlaylistCovers>();
        let origin = playlist.map(|playlist| playlist.cover_origin.clone());
        let removable = covers
            && match &origin {
                Some(origin) => {
                    !features.has::<FixedCovers>()
                        && match self.picker.cover() {
                            CoverEdit::Keep => origin.removable(),
                            CoverEdit::Replace(_) => true,
                            CoverEdit::Remove => false,
                        }
                }
                None => matches!(self.picker.cover(), CoverEdit::Replace(_)),
            };
        (covers, removable, origin)
    }

    /// The cover preview with its buttons beside the name field, shared by creating and editing a
    /// playlist. The cover buttons show only where the provider takes a cover.
    fn appearance_row(
        &self,
        shelf: Shelf,
        playlist: Option<&Playlist>,
        missing_error: bool,
        placed: &[FocusHandle],
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = *cx.theme();
        let (covers, removable, origin) = self.cover_controls(shelf, playlist, cx);
        let preview = self.preview(playlist);

        div()
            .flex()
            .gap(theme.metrics.pad)
            .child(
                Artwork::new(preview)
                    .size(theme.metrics.cover)
                    .corner_radius(theme.radius)
                    .fallback(PinKind::Playlist.icon())
                    .flex_none(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(self.name_form(missing_error, placed, cx))
                    .when(covers, |column| {
                        column.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(match self.picker.is_picking() {
                                    true => Button::new("cancel-playlist-cover")
                                        .outline()
                                        .small()
                                        .icon("icons/x.svg")
                                        .label(t!("common-cancel"))
                                        .track_focus(&self.cover_focus)
                                        .tab_index(0)
                                        .focus_visible(|style| style.border_color(theme.primary))
                                        .on_action(cx.listener(|this, _: &Submit, _, cx| {
                                            cx.stop_propagation();
                                            this.cancel_cover_pick(cx);
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_cover_pick(cx);
                                        })),
                                    false => Button::new("choose-playlist-cover")
                                        .outline()
                                        .small()
                                        .icon("icons/image.svg")
                                        .label(t!("playlist-cover-choose"))
                                        .track_focus(&self.cover_focus)
                                        .tab_index(0)
                                        .focus_visible(|style| style.border_color(theme.primary))
                                        .on_action(cx.listener(|this, _: &Submit, _, cx| {
                                            cx.stop_propagation();
                                            this.choose_cover(cx);
                                        }))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.choose_cover(cx)),
                                        ),
                                })
                                .when(removable, |row| {
                                    let click_origin = origin.clone();
                                    let submit_origin = origin.clone();
                                    row.child(
                                        Button::new("remove-playlist-cover")
                                            .ghost()
                                            .small()
                                            .icon("icons/image-off.svg")
                                            .label(t!("playlist-cover-remove"))
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .track_focus(&self.remove_cover_focus)
                                            .tab_index(0)
                                            .focus_visible(|style| {
                                                style.border_color(theme.primary)
                                            })
                                            .on_action(cx.listener(
                                                move |this, _: &Submit, _, cx| {
                                                    cx.stop_propagation();
                                                    this.remove_cover(submit_origin.as_ref(), cx);
                                                },
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.remove_cover(click_origin.as_ref(), cx)
                                            })),
                                    )
                                }),
                        )
                    }),
            )
    }

    /// Where a blank new playlist goes, the streaming account or the local files. It shows only
    /// while both are there to take one, since songs already picked decide it for themselves.
    fn shelves(&self, edit: &Edit, cx: &mut Context<Self>) -> Option<(Div, [bool; 2])> {
        let Edit::Create { addition, shelf } = edit else {
            return None;
        };
        let sonora = Sonora::global(cx);
        let session = sonora.session.read(cx);
        let library = sonora.library.read(cx);
        let provider = session
            .provider_name()
            .filter(|_| session.authenticated())?;
        if !addition.is_empty() || session.local_paths().is_empty() {
            return None;
        }
        let theme = *cx.theme();
        let chosen = *shelf;
        let options = [
            (SharedString::from(provider), Shelf::Streaming),
            (t!("common-local-files"), Shelf::Local),
        ];
        let mut enabled = [false; 2];
        let items = options
            .into_iter()
            .enumerate()
            .map(|(index, (label, option))| {
                let ready = library.state(option).ready().is_some();
                enabled[index] = ready;
                Button::new(("playlist-shelf", index))
                    .label(label)
                    .small()
                    .ghost()
                    .selected(option == chosen)
                    .disabled(!ready)
                    .when(ready, |button| {
                        button
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .track_focus(&self.shelf_focuses[index])
                            .tab_index(0)
                            .focus_visible(|style| style.border_color(theme.primary))
                            .on_action(cx.listener(move |this, _: &Submit, _, cx| {
                                cx.stop_propagation();
                                this.choose_shelf(option, cx);
                            }))
                            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "space"
                                    && !event.keystroke.modifiers.modified()
                                {
                                    cx.stop_propagation();
                                    this.choose_shelf(option, cx);
                                }
                            }))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.choose_shelf(option, cx)),
                            )
                    })
            })
            .collect::<Vec<_>>();
        let bar = TabBar::new("playlist-shelf")
            .items(items)
            .name(t!("playlist-create-shelf"))
            .flex_none();
        // The modal sets each child in a block that would stretch the bar to its full width.
        Some((div().flex().child(bar), enabled))
    }

    /// What else the dialog for a blank new playlist offers. The local shelf takes a playlist
    /// from a playlist file or from a folder of music, once a music folder is there and, when the
    /// dialog offers a choice of shelf, only while the local one is chosen. A streaming shelf
    /// whose provider files playlists into folders takes a new folder instead. The buttons take a
    /// row of their own that wraps, so a long translation never squeezes the title.
    fn imports(&self, edit: &Edit, choosing: bool, cx: &mut Context<Self>) -> (Option<Div>, usize) {
        let Edit::Create { addition, shelf } = edit else {
            return (None, 0);
        };
        if !addition.is_empty() {
            return (None, 0);
        }
        let shelf = *shelf;
        let theme = *cx.theme();
        let session = Sonora::global(cx).session.read(cx);
        let importable = !session.local_paths().is_empty() && (!choosing || shelf.local());
        let filing = session.features_of(shelf).has::<dyn FolderEdits>();
        let button = |id, icon, label, focus: &FocusHandle| {
            Button::new(id)
                .outline()
                .small()
                .icon(icon)
                .label(label)
                .track_focus(focus)
                .tab_index(0)
                .focus_visible(|style| style.border_color(theme.primary))
        };
        let import = |id, icon, label, focus: &FocusHandle, run: fn(&mut App)| {
            button(id, icon, label, focus)
                .on_action(cx.listener(move |this, _: &Submit, window, cx| {
                    cx.stop_propagation();
                    this.close(window, cx);
                    run(cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close(window, cx);
                    run(cx);
                }))
        };
        let offered = match (importable, filing) {
            (true, _) => vec![
                import(
                    "import-playlist",
                    "icons/file-music.svg",
                    t!("menu-import-playlist"),
                    &self.import_focuses[0],
                    crate::shared::local::import_playlist,
                ),
                import(
                    "playlist-from-folder",
                    "icons/folder-open.svg",
                    t!("menu-playlist-from-folder"),
                    &self.import_focuses[1],
                    crate::shared::local::playlist_from_folder,
                ),
            ],
            (false, true) => vec![
                button(
                    "create-folder",
                    "icons/folder-plus.svg",
                    t!("menu-new-folder"),
                    &self.import_focuses[0],
                )
                .on_action(cx.listener(move |this, _: &Submit, window, cx| {
                    cx.stop_propagation();
                    let edit = Edit::CreateFolder {
                        shelf,
                        parent: None,
                        filing: None,
                    };
                    this.show(edit, window, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let edit = Edit::CreateFolder {
                        shelf,
                        parent: None,
                        filing: None,
                    };
                    this.show(edit, window, cx);
                })),
            ],
            (false, false) => return (None, 0),
        };
        let count = offered.len();
        (
            Some(div().flex().flex_wrap().gap_2().children(offered)),
            count,
        )
    }

    fn song_candidates(&self, shelf: Shelf, cx: &App) -> Vec<Track> {
        let sonora = Sonora::global(cx);
        let library = sonora.library.read(cx);
        let session = sonora.session.read(cx);
        let query = self.song_query.read(cx).text().trim();
        let search_hits: Vec<Track> = match (
            !query.is_empty() && session.primary_shelf() == shelf,
            &self.song_search,
        ) {
            (true, Some(search)) => search.read(cx).catalog_songs(query),
            _ => Vec::new(),
        };
        collect_candidates(
            shelf,
            query,
            library.state(shelf).tracks(),
            &search_hits,
            MAX_CANDIDATES,
        )
    }

    /// Searchable song list and selected chips for picking songs when creating a new playlist.
    fn songs_picker(
        &mut self,
        edit: &Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let Edit::Create { addition, shelf } = edit else {
            self.song_row_order.clear();
            self.focused_song = None;
            return None;
        };
        if !addition.is_empty() {
            self.song_row_order.clear();
            self.focused_song = None;
            return None;
        }
        let shelf = *shelf;
        let theme = *cx.theme();
        let query = self.song_query.read(cx).text().trim().to_owned();
        let candidates = self.song_candidates(shelf, cx);
        let total = candidates.len();
        let new_order: Vec<TrackId> = candidates
            .iter()
            .filter_map(|track| track.id.clone())
            .collect();
        for id in &new_order {
            self.song_row_focuses
                .entry(id.clone())
                .or_insert_with(|| cx.focus_handle());
        }
        if let Some(focused_id) = self.focused_song.clone()
            && self
                .song_row_focuses
                .get(&focused_id)
                .is_some_and(|focus| focus.is_focused(window))
            && !new_order.contains(&focused_id)
        {
            self.focused_song = None;
            let query_focus = self.song_query.read(cx).focus_handle(cx);
            window.focus(&query_focus, cx);
        }
        self.song_row_order = new_order;

        let primary = Sonora::global(cx).session.read(cx).primary_shelf() == shelf;
        let loading = !query.is_empty()
            && primary
            && self
                .song_search
                .as_ref()
                .is_some_and(|search| search.read(cx).is_loading());
        let search_error = !query.is_empty()
            && primary
            && self
                .song_search
                .as_ref()
                .is_some_and(|search| search.read(cx).tracks_error(&query).is_some());
        let picked_ids: HashSet<TrackId> = self
            .picked_tracks
            .iter()
            .filter_map(|track| track.id.clone())
            .collect();
        for id in &picked_ids {
            self.chip_focuses
                .entry(id.clone())
                .or_insert_with(|| cx.focus_handle());
        }
        self.chip_focuses.retain(|id, _| picked_ids.contains(id));

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                Label::new(t!("playlist-songs-label"))
                    .eyebrow()
                    .spoken("playlist-songs-label"),
            )
            .child(match self.picked_tracks.is_empty() {
                true => Label::new(t!("playlist-songs-none-selected"))
                    .spoken("playlist-songs-none-selected")
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground),
                false => Label::new(t!(
                    "playlist-songs-selected",
                    count = self.picked_tracks.len()
                ))
                .spoken("playlist-songs-selected")
                .text_size(theme.text(Text::Small))
                .text_color(theme.primary),
            });

        let selected = (!self.picked_tracks.is_empty()).then(|| {
            div()
                .id("playlist-picked-songs")
                .track_scroll(&self.chips_scroll)
                .max_h(SELECTED_CHIPS_MAX_HEIGHT)
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(self.picked_tracks.iter().filter_map(|track| {
                    let id = track.id.clone()?;
                    let button_id = SharedString::from(format!("playlist-picked-song-{id}"));
                    let name = SharedString::from(track.name.clone());
                    let chip_focus = self.chip_focuses.get(&id)?;
                    let id_submit = id.clone();
                    let id_space = id.clone();
                    Some(
                        Button::new(button_id)
                            .secondary()
                            .small()
                            .icon("icons/x.svg")
                            .label(name)
                            .name(t!("playlist-songs-remove", name = &track.name))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .track_focus(chip_focus)
                            .tab_index(0)
                            .focus_visible(|style| style.border_color(theme.primary))
                            .on_action(cx.listener(move |this, _: &Submit, window, cx| {
                                cx.stop_propagation();
                                this.remove_picked_track(&id_submit, Some(window), cx);
                            }))
                            .on_key_down(cx.listener(
                                move |this, event: &KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "space"
                                        && !event.keystroke.modifiers.modified()
                                    {
                                        cx.stop_propagation();
                                        this.remove_picked_track(&id_space, Some(window), cx);
                                    }
                                },
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_picked_track(&id, Some(window), cx);
                            })),
                    )
                }))
        });

        let list_body: AnyElement = if candidates.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_3()
                .child(match loading {
                    true => Spinner::new("playlist-songs-loading").into_any_element(),
                    false if !query.is_empty() && search_error => {
                        Label::new(t!("playlist-songs-error"))
                            .vacant()
                            .spoken("playlist-songs-error")
                            .into_any_element()
                    }
                    false if !query.is_empty() => Label::new(t!("search-no-matches"))
                        .vacant()
                        .spoken("playlist-songs-no-matches")
                        .into_any_element(),
                    false => Label::new(t!("playlist-songs-empty"))
                        .vacant()
                        .spoken("playlist-songs-empty")
                        .into_any_element(),
                })
                .into_any_element()
        } else {
            div()
                .id("playlist-song-list")
                .size_full()
                .role(Role::List)
                .aria_label(t!("playlist-songs-label"))
                .child(
                    Scroller::new("playlist-song-results", &self.song_scrollbar)
                        .size_full()
                        .p_1()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(candidates.into_iter().enumerate().map(|(index, track)| {
                            let picked =
                                track.id.as_ref().is_some_and(|id| picked_ids.contains(id));
                            let subtitle = match track.artists.is_empty() {
                                true => SharedString::default(),
                                false => SharedString::from(track.artists.clone()),
                            };
                            let spoken = song_spoken_label(&track.name, &track.artists);
                            let key: SharedString = match track.id.as_ref() {
                                Some(id) => id.to_string().into(),
                                None => format!("row-{index}").into(),
                            };
                            let row_id = SharedString::from(format!("playlist-song-option-{key}"));
                            let check_id = SharedString::from(format!("playlist-song-check-{key}"));
                            let row_focus = track
                                .id
                                .as_ref()
                                .and_then(|id| self.song_row_focuses.get(id));
                            let toggle_click = track.clone();
                            let toggle_space = track.clone();

                            div()
                                .id(row_id)
                                .role(Role::CheckBox)
                                .aria_label(spoken)
                                .aria_toggled(Toggled::from(picked))
                                .aria_position_in_set(index + 1)
                                .aria_size_of_set(total)
                                .flex()
                                .items_center()
                                .gap(theme.metrics.pad)
                                .px_2()
                                .py_1p5()
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .cursor_pointer()
                                .when_some(row_focus, |row, focus| {
                                    row.track_focus(focus)
                                        .tab_index(0)
                                        .focus_visible(|style| style.border_color(theme.primary))
                                })
                                .when(picked, |row| row.bg(theme.secondary))
                                .hover(move |style| style.bg(theme.secondary_hover))
                                .on_action(cx.listener(|_, _: &Submit, _, cx| {
                                    cx.stop_propagation();
                                }))
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, _, cx| {
                                        if event.keystroke.key == "space"
                                            && !event.keystroke.modifiers.modified()
                                        {
                                            cx.stop_propagation();
                                            this.toggle_track(toggle_space.clone(), cx);
                                        }
                                    },
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_track(toggle_click.clone(), cx);
                                }))
                                .child(Checkbox::new(check_id, picked).silent())
                                .child(
                                    Artwork::new(track.cover.clone())
                                        .size(theme.metrics.control_small)
                                        .corner_radius(theme.radius / 2.)
                                        .fallback("icons/music.svg")
                                        .flex_none(),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(theme.text(Text::Body))
                                                .text_color(theme.foreground)
                                                .child(track.name),
                                        )
                                        .when(!subtitle.is_empty(), |col| {
                                            col.child(
                                                div()
                                                    .truncate()
                                                    .text_size(theme.text(Text::Small))
                                                    .text_color(theme.muted_foreground)
                                                    .child(subtitle),
                                            )
                                        }),
                                )
                                .when(!track.duration.is_zero(), |row| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .text_size(theme.text(Text::Small))
                                            .text_color(theme.muted_foreground)
                                            .font_features(tabular())
                                            .child(clock(track.duration)),
                                    )
                                })
                        })),
                )
                .into_any_element()
        };

        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    let step = match event.keystroke.key.as_str() {
                        "down" => 1isize,
                        "up" => -1isize,
                        _ => return,
                    };
                    if this.step_song_list(step, window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(header)
                .when_some(selected, |col, row| col.child(row))
                .child(
                    div()
                        .key_context(FORM_CONTEXT)
                        .on_action(|_: &Submit, _, cx| cx.stop_propagation())
                        .child(self.song_query.clone()),
                )
                .child(
                    div()
                        .relative()
                        .h(SONG_LIST_HEIGHT)
                        .w_full()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .child(list_body),
                ),
        )
    }
}

impl Overlay for PlaylistEditor {
    fn open(&self, _: &Window, _: &App) -> bool {
        self.edit.is_some()
    }
}

impl Render for PlaylistEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(edit) = self.edit.clone() else {
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let current_details = match &edit {
            Edit::Details(playlist) => Some(
                Sonora::global(cx)
                    .library
                    .read(cx)
                    .playlist(&playlist.id)
                    .cloned()
                    .unwrap_or_else(|| playlist.clone()),
            ),
            _ => None,
        };
        let shelves = self.shelves(&edit, cx);
        let songs = self.songs_picker(&edit, window, cx);
        let (imports, import_count) = self.imports(&edit, shelves.is_some(), cx);
        let can_apply = self.can_apply(cx);

        let mut tab_order = Vec::new();
        if let Some((_, enabled)) = &shelves {
            for (focus, is_enabled) in self.shelf_focuses.iter().zip(enabled.iter()) {
                if *is_enabled {
                    tab_order.push(focus.clone());
                }
            }
        }
        let name_at = (!edit.plain()).then(|| {
            let at = tab_order.len();
            tab_order.push(self.name.read(cx).focus_handle(cx));
            at
        });
        match (&edit, &current_details) {
            (Edit::Create { shelf, .. }, _) => {
                let (covers, removable, _) = self.cover_controls(*shelf, None, cx);
                if covers {
                    tab_order.push(self.cover_focus.clone());
                }
                if removable {
                    tab_order.push(self.remove_cover_focus.clone());
                }
            }
            (Edit::Details(_), Some(playlist)) => {
                let (covers, removable, _) =
                    self.cover_controls(Shelf::of(&playlist.id), Some(playlist), cx);
                if covers {
                    tab_order.push(self.cover_focus.clone());
                }
                if removable {
                    tab_order.push(self.remove_cover_focus.clone());
                }
            }
            _ => {}
        }
        if songs.is_some() {
            for track in &self.picked_tracks {
                if let Some(handle) = track.id.as_ref().and_then(|id| self.chip_focuses.get(id)) {
                    tab_order.push(handle.clone());
                }
            }
            tab_order.push(self.song_query.read(cx).focus_handle(cx));
            for id in &self.song_row_order {
                if let Some(handle) = self.song_row_focuses.get(id) {
                    tab_order.push(handle.clone());
                }
            }
        }
        tab_order.extend(self.import_focuses.iter().take(import_count).cloned());
        tab_order.push(self.cancel_focus.clone());
        if can_apply {
            tab_order.push(self.apply_focus.clone());
        }
        self.tab_order = tab_order;

        let placed = match name_at {
            Some(at) => self.tab_order[at + 1..]
                .iter()
                .chain(self.tab_order[..at].iter())
                .cloned()
                .collect(),
            None => Vec::new(),
        };

        let width = theme.metrics.cover * 2.8;
        // The cover preview sits beside the name field, so the dialog widens by the preview and
        // its gap to keep the field as wide as a plain name dialog.
        let width = match &edit {
            Edit::Create { .. } | Edit::Details(_) => {
                width + theme.metrics.cover + theme.metrics.pad
            }
            _ => width,
        };

        div()
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &NextField, window, cx| {
                cx.stop_propagation();
                this.step_modal_focus(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousField, window, cx| {
                cx.stop_propagation();
                this.step_modal_focus(-1, window, cx);
            }))
            .child(
                Modal::new("playlist-editor", edit.title())
                    .focus(self.focus.handle())
                    .w(width)
                    .when_some(edit.detail(), Modal::detail)
                    .when_some(shelves.map(|(view, _)| view), Modal::child)
                    .map(|modal| match (&edit, &current_details) {
                        (Edit::Create { shelf, .. }, _) => {
                            modal.child(self.appearance_row(*shelf, None, true, &placed, cx))
                        }
                        (Edit::Details(_), Some(playlist)) => modal.child(self.appearance_row(
                            Shelf::of(&playlist.id),
                            Some(playlist),
                            true,
                            &placed,
                            cx,
                        )),
                        _ if edit.plain() => modal,
                        _ => modal.child(self.name_form(false, &placed, cx)),
                    })
                    .when_some(songs, Modal::child)
                    .when_some(imports, Modal::child)
                    .action(
                        Button::new("cancel-playlist-edit")
                            .ghost()
                            .label(t!("common-cancel"))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .track_focus(&self.cancel_focus)
                            .tab_index(0)
                            .focus_visible(|style| style.border_color(theme.primary))
                            .on_action(cx.listener(|this, _: &Submit, window, cx| {
                                cx.stop_propagation();
                                this.close(window, cx);
                            }))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .action(
                        Button::new("apply-playlist-edit")
                            .when_else(
                                edit.deletes(),
                                |button| button.destructive(),
                                |button| button.primary(),
                            )
                            .label(edit.confirm())
                            .disabled(!can_apply)
                            .when(can_apply, |button| {
                                button
                                    .border_1()
                                    .border_color(gpui::transparent_black())
                                    .track_focus(&self.apply_focus)
                                    .tab_index(0)
                                    .focus_visible(|style| style.border_color(theme.foreground))
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    )
                    .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .on_submit(cx.listener(|this, _, window, cx| this.apply(window, cx))),
            )
            .into_any_element()
    }
}

/// Collects candidate tracks on `shelf` matching `query`, putting `search_hits` first when
/// searching and deduplicating by `TrackId`.
fn collect_candidates(
    shelf: Shelf,
    query: &str,
    library_tracks: &[Track],
    search_hits: &[Track],
    limit: usize,
) -> Vec<Track> {
    if limit == 0 {
        return Vec::new();
    }
    let query = query.trim();
    let folded = fold(query);
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();

    let mut push = |track: &Track| -> bool {
        let Some(id) = track.id.as_ref() else {
            return candidates.len() >= limit;
        };
        if Shelf::of_track(id) != shelf || !seen.insert(id.clone()) {
            return candidates.len() >= limit;
        }
        candidates.push(track.clone());
        candidates.len() >= limit
    };

    if !query.is_empty() {
        for track in search_hits {
            if push(track) {
                return candidates;
            }
        }
    }
    for track in library_tracks {
        if (query.is_empty()
            || holds(&track.name, &folded)
            || holds(&track.artists, &folded)
            || holds(&track.album, &folded))
            && push(track)
        {
            return candidates;
        }
    }
    candidates
}

fn toggle_picked(picked: &mut Vec<Track>, track: Track) {
    let Some(id) = track.id.as_ref() else {
        return;
    };
    if let Some(pos) = picked.iter().position(|held| held.id.as_ref() == Some(id)) {
        picked.remove(pos);
    } else {
        picked.push(track);
    }
}

fn retain_shelf(picked: &mut Vec<Track>, shelf: Shelf) {
    picked.retain(|track| {
        track
            .id
            .as_ref()
            .is_some_and(|id| Shelf::of_track(id) == shelf)
    });
}

fn invalidate_streaming_picks(picked: &mut Vec<Track>) -> bool {
    let before = picked.len();
    retain_shelf(picked, Shelf::Local);
    picked.len() != before
}

/// Appends track IDs from `picked` onto `ids` in pick order, skipping tracks already present.
fn merge_picked_tracks(ids: &mut Vec<TrackId>, picked: impl IntoIterator<Item = Track>) {
    let mut seen: HashSet<TrackId> = ids.iter().cloned().collect();
    for track in picked {
        if let Some(id) = track.id
            && seen.insert(id.clone())
        {
            ids.push(id);
        }
    }
}

/// Validates a playlist name for blank input or duplicate names on the same shelf.
fn validate_playlist_name(
    name: &str,
    existing: &[Playlist],
    exclude: Option<&ItemId>,
) -> Option<NameProblem> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Some(NameProblem::Missing);
    }
    let folded = fold(trimmed);
    if existing
        .iter()
        .any(|playlist| exclude != Some(&playlist.id) && fold(playlist.name.trim()) == folded)
    {
        return Some(NameProblem::Duplicate);
    }
    None
}

/// Formats the screen-reader label for a song picker row as `"title, artist"`, or `"title"` alone
/// when no artist is present.
fn song_spoken_label(title: &str, artists: &str) -> SharedString {
    match artists.trim().is_empty() {
        true => SharedString::from(title.to_owned()),
        false => SharedString::from(format!("{title}, {artists}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: TrackId, name: &str, artists: &str, album: &str) -> Track {
        Track {
            id: Some(id),
            name: name.to_owned(),
            artists: artists.into(),
            album: album.into(),
            ..Track::default()
        }
    }

    #[test]
    fn candidates_filter_shelf_and_deduplicate() {
        let s1 = track(
            TrackId::Provider("yt-1".into()),
            "Nightcall",
            "Kavinsky",
            "OutRun",
        );
        let s2 = track(
            TrackId::Provider("yt-2".into()),
            "Midnight",
            "M83",
            "Hurry Up",
        );
        let local = track(TrackId::Local("night.flac".into()), "Night", "Local", "");
        let library = vec![s1.clone(), s2.clone(), local.clone()];
        let search = vec![s1.clone()];

        let streaming = collect_candidates(Shelf::Streaming, "night", &library, &search, 50);
        assert_eq!(streaming.len(), 2);
        assert_eq!(streaming[0].id, s1.id);
        assert_eq!(streaming[1].id, s2.id);

        let local_only = collect_candidates(Shelf::Local, "night", &library, &search, 50);
        assert_eq!(local_only.len(), 1);
        assert_eq!(local_only[0].id, local.id);
    }

    #[test]
    fn toggle_and_shelf_retention_keep_valid_selection() {
        let streaming = track(TrackId::Provider("yt-1".into()), "Song A", "Artist", "");
        let local = track(TrackId::Local("a.flac".into()), "Song B", "Artist", "");
        let mut picked = Vec::new();

        toggle_picked(&mut picked, streaming.clone());
        toggle_picked(&mut picked, local.clone());
        assert_eq!(picked.len(), 2);

        toggle_picked(&mut picked, streaming.clone());
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].id, local.id);

        toggle_picked(&mut picked, streaming);
        retain_shelf(&mut picked, Shelf::Streaming);
        assert_eq!(picked.len(), 1);
        assert!(picked[0].id.as_ref().is_some_and(|id| !id.is_local()));
    }

    #[test]
    fn cover_picker_state_transitions_table() {
        use music::cover::Unusable;

        let cover_a = PathBuf::from("a.png");
        let cover_b = PathBuf::from("b.png");
        let picked_a = PickedCover {
            path: cover_a.clone(),
            bytes: vec![1, 2, 3].into(),
        };
        let picked_b = PickedCover {
            path: cover_b.clone(),
            bytes: vec![4, 5, 6].into(),
        };

        enum Step {
            Start,
            Finish(
                u64,
                Option<(PathBuf, Result<Vec<u8>, Unusable>)>,
                Option<Unusable>,
            ),
            Cancel,
            Remove(bool),
            ShelfCovers(bool),
            Reset,
        }

        let cases: Vec<(&str, Vec<Step>, bool, CoverEdit)> = vec![
            (
                "valid pick sets Replace",
                vec![
                    Step::Start,
                    Step::Finish(1, Some((cover_a.clone(), Ok(vec![1, 2, 3]))), None),
                ],
                false,
                CoverEdit::Replace(picked_a.clone()),
            ),
            (
                "unusable pick keeps previous cover and returns error",
                vec![
                    Step::Start,
                    Step::Finish(
                        1,
                        Some((cover_a.clone(), Err(Unusable::TooLarge))),
                        Some(Unusable::TooLarge),
                    ),
                ],
                false,
                CoverEdit::Keep,
            ),
            (
                "cancel drops in-flight check result",
                vec![
                    Step::Start,
                    Step::Cancel,
                    Step::Finish(1, Some((cover_a.clone(), Ok(vec![1, 2, 3]))), None),
                ],
                false,
                CoverEdit::Keep,
            ),
            (
                "cancel suppresses stale error toast from in-flight check",
                vec![
                    Step::Start,
                    Step::Cancel,
                    Step::Finish(1, Some((cover_a.clone(), Err(Unusable::TooLarge))), None),
                ],
                false,
                CoverEdit::Keep,
            ),
            (
                "reset keeps generation monotonic and drops stale error",
                vec![
                    Step::Start,
                    Step::Reset,
                    Step::Start,
                    Step::Finish(1, Some((cover_a.clone(), Err(Unusable::NotAPicture))), None),
                ],
                true,
                CoverEdit::Keep,
            ),
            (
                "remove during pick clears picking and ignores late completion",
                vec![
                    Step::Start,
                    Step::Remove(true),
                    Step::Finish(1, Some((cover_a.clone(), Ok(vec![1, 2, 3]))), None),
                ],
                false,
                CoverEdit::Remove,
            ),
            (
                "close and reopen before check finishes ignores old generation",
                vec![
                    Step::Start,
                    Step::Reset,
                    Step::Start,
                    Step::Finish(1, Some((cover_a.clone(), Ok(vec![1, 2, 3]))), None),
                    Step::Finish(2, Some((cover_b.clone(), Ok(vec![4, 5, 6]))), None),
                ],
                false,
                CoverEdit::Replace(picked_b),
            ),
            (
                "switching to shelf without cover support cancels pick and clears cover",
                vec![
                    Step::Start,
                    Step::Finish(1, Some((cover_a.clone(), Ok(vec![1, 2, 3]))), None),
                    Step::Start,
                    Step::ShelfCovers(false),
                    Step::Finish(2, Some((cover_b, Ok(vec![4, 5, 6]))), None),
                ],
                false,
                CoverEdit::Keep,
            ),
            (
                "switching to shelf with cover support preserves Replace",
                vec![
                    Step::Start,
                    Step::Finish(1, Some((cover_a, Ok(vec![1, 2, 3]))), None),
                    Step::ShelfCovers(true),
                ],
                false,
                CoverEdit::Replace(picked_a),
            ),
        ];

        for (label, steps, expected_picking, expected_cover) in cases {
            let mut picker = CoverPicker::default();
            for step in steps {
                match step {
                    Step::Start => {
                        picker.start();
                    }
                    Step::Finish(generation, outcome, expected_err) => {
                        assert_eq!(picker.finish(generation, outcome), expected_err, "{label}");
                    }
                    Step::Cancel => {
                        picker.cancel();
                    }
                    Step::Remove(removable) => picker.remove(removable),
                    Step::ShelfCovers(supports) => picker.clear_for_shelf(supports),
                    Step::Reset => picker.reset(),
                }
            }
            assert_eq!(picker.is_picking(), expected_picking, "{label}");
            assert_eq!(picker.cover(), &expected_cover, "{label}");
        }
    }

    #[test]
    fn playlist_name_validation_checks_missing_and_duplicates() {
        let existing = vec![
            Playlist {
                id: ItemId::local("pl-1"),
                name: "Chill Vibes".to_owned(),
                ..Default::default()
            },
            Playlist {
                id: ItemId::local("pl-2"),
                name: "Workout".to_owned(),
                ..Default::default()
            },
            Playlist {
                id: ItemId::local("pl-3"),
                name: " Mix ".to_owned(),
                ..Default::default()
            },
        ];

        assert_eq!(
            validate_playlist_name("", &existing, None),
            Some(NameProblem::Missing)
        );
        assert_eq!(
            validate_playlist_name("   \t ", &existing, None),
            Some(NameProblem::Missing)
        );
        assert_eq!(
            validate_playlist_name("  chill vibes ", &existing, None),
            Some(NameProblem::Duplicate)
        );
        assert_eq!(
            validate_playlist_name("Mix", &existing, None),
            Some(NameProblem::Duplicate)
        );
        assert_eq!(validate_playlist_name("Late Night", &existing, None), None);

        // Editing pl-1 may keep its own name, but cannot rename to pl-2's name.
        assert_eq!(
            validate_playlist_name("Chill Vibes", &existing, Some(&ItemId::local("pl-1"))),
            None
        );
        assert_eq!(
            validate_playlist_name("WORKOUT", &existing, Some(&ItemId::local("pl-1"))),
            Some(NameProblem::Duplicate)
        );
    }

    #[test]
    fn song_spoken_label_formats_title_and_artist() {
        assert_eq!(
            song_spoken_label("Nightcall", "Kavinsky").as_ref(),
            "Nightcall, Kavinsky"
        );
        assert_eq!(song_spoken_label("Untitled", "").as_ref(), "Untitled");
        assert_eq!(song_spoken_label("Untitled", "   ").as_ref(), "Untitled");
    }

    #[test]
    fn merge_picked_tracks_preserves_pick_order_and_deduplicates() {
        let mut ids = vec![
            TrackId::Provider("p-existing".into()),
            TrackId::Provider("p-first".into()),
        ];
        let picked = vec![
            track(TrackId::Provider("p-first".into()), "Dup", "", ""),
            track(TrackId::Provider("p-z".into()), "Zebra", "", ""),
            track(TrackId::Provider("p-a".into()), "Alpha", "", ""),
            track(TrackId::Provider("p-z".into()), "Zebra Again", "", ""),
            track(TrackId::Provider("p-m".into()), "Middle", "", ""),
        ];

        merge_picked_tracks(&mut ids, picked);
        assert_eq!(
            ids,
            vec![
                TrackId::Provider("p-existing".into()),
                TrackId::Provider("p-first".into()),
                TrackId::Provider("p-z".into()),
                TrackId::Provider("p-a".into()),
                TrackId::Provider("p-m".into()),
            ]
        );
    }

    #[test]
    fn candidates_stop_at_limit_after_filtering_duplicates_and_other_shelves() {
        let wrong_shelf = track(TrackId::Local("night.flac".into()), "Night", "Local", "");
        let dup = track(TrackId::Provider("p-1".into()), "Night 1", "Artist", "");
        let p2 = track(TrackId::Provider("p-2".into()), "Night 2", "Artist", "");
        let p3 = track(TrackId::Provider("p-3".into()), "Night 3", "Artist", "");
        let search = vec![wrong_shelf, dup.clone(), dup, p2.clone()];
        let library = vec![p2, p3];

        let picked = collect_candidates(Shelf::Streaming, "night", &library, &search, 2);
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0].id, Some(TrackId::Provider("p-1".into())));
        assert_eq!(picked[1].id, Some(TrackId::Provider("p-2".into())));

        let empty = collect_candidates(Shelf::Streaming, "night", &library, &search, 0);
        assert!(empty.is_empty());
    }

    #[test]
    fn invalidate_streaming_picks_clears_only_streaming_tracks() {
        let streaming = track(TrackId::Provider("sp-1".into()), "Song A", "Artist", "");
        let local = track(TrackId::Local("local.flac".into()), "Song B", "Artist", "");
        let mut picked = vec![streaming, local.clone()];

        assert!(invalidate_streaming_picks(&mut picked));
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].id, local.id);
        assert!(!invalidate_streaming_picks(&mut picked));
    }
}
