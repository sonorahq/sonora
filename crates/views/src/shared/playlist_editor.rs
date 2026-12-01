use gpui::prelude::*;
use gpui::{
    App, Context, Div, Entity, FocusHandle, Global, PathPromptOptions, Render, SharedString, Task,
    Window, div,
};
use i18n::t;
use music::Playlist;
use state::{Addition, CoverEdit, Leaving, LibraryEvent, MixedPlaylist, Outcome, Shelf, Sonora, Toasts, cover_problem};
use ui::{ActiveTheme as _, Artwork, Button, Modal, PinKind, TabBar};
use ui::{Dismiss, FORM_CONTEXT, Field, Form, Input, Submit};

#[derive(Clone)]
pub(crate) enum Edit {
    /// A Sonora-owned playlist that may contain streaming and local tracks.
    MixedCreate,
    Create {
        addition: Addition,
        shelf: Shelf,
    },
    /// The name and the cover of an owned playlist.
    Details(Playlist),
    MixedDetails(Playlist),
    Delete(Playlist),
    MixedDelete(MixedPlaylist),
    Again {
        playlist: Playlist,
        track: String,
        leaving: Option<Leaving>,
    },
}

pub(crate) struct PlaylistEditor {
    edit: Option<Edit>,
    name: Entity<Input>,
    /// What saving does to the cover, which the preview already shows.
    cover: CoverEdit,
    picking: Option<Task<()>>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
}

struct Installed(Entity<PlaylistEditor>);

impl Global for Installed {}

impl PlaylistEditor {
    pub fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let editor = cx.new(|cx| Self {
                edit: None,
                name: cx.new(|cx| Input::new("playlist-name-placeholder", cx)),
                cover: CoverEdit::Keep,
                picking: None,
                focus: cx.focus_handle(),
                restore: None,
            });
            cx.set_global(Installed(editor));
        }
        cx.global::<Installed>().0.clone()
    }

    pub fn open(edit: Edit, window: &mut Window, cx: &mut App) {
        let editor = Self::entity(cx);
        editor.update(cx, |this, cx| this.show(edit, window, cx));
    }

    fn show(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let name = match &edit {
            Edit::Details(playlist) | Edit::MixedDetails(playlist) => playlist.name.clone(),
            _ => String::new(),
        };
        self.restore = window.focused(cx);
        self.cover = CoverEdit::Keep;
        self.picking = None;
        self.name.update(cx, |input, cx| input.set_text(name, cx));
        match plain(&edit) {
            true => window.focus(&self.focus, cx),
            false => self.name.update(cx, |input, cx| input.focus(window, cx)),
        }
        self.edit = Some(edit);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        self.picking = None;
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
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
        self.picking = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let checked = cx
                .background_spawn({
                    let path = path.clone();
                    async move { music::cover::check_file(&path) }
                })
                .await;
            this.update(cx, |this, cx| {
                match checked {
                    Ok(()) => this.cover = CoverEdit::Replace(path),
                    Err(unusable) => Toasts::show(Outcome::Failed, cover_problem(unusable), cx),
                }
                this.picking = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose_shelf(&mut self, chosen: Shelf, cx: &mut Context<Self>) {
        match &mut self.edit {
            Some(Edit::Create { shelf, .. }) => *shelf = chosen,
            Some(Edit::MixedCreate) => {
                self.edit = Some(Edit::Create {
                    addition: Addition::Tracks(Vec::new()),
                    shelf: chosen,
                });
            }
            _ => {}
        }
        cx.notify();
    }

    fn choose_mixed(&mut self, cx: &mut Context<Self>) {
        self.edit = Some(Edit::MixedCreate);
        cx.notify();
    }

    fn remove_cover(&mut self, cx: &mut Context<Self>) {
        self.cover = CoverEdit::Remove;
        cx.notify();
    }

    /// The cover the preview shows: the picked file, nothing once removed, and otherwise the
    /// playlist's current cover as the library knows it.
    fn preview(&self, playlist: &Playlist, cx: &App) -> Option<SharedString> {
        match &self.cover {
            CoverEdit::Replace(path) => Some(format!("file://{}", path.display()).into()),
            CoverEdit::Remove => None,
            CoverEdit::Keep => Sonora::global(cx)
                .library
                .read(cx)
                .playlist(&playlist.id)
                .unwrap_or(playlist)
                .cover
                .clone()
                .map(Into::into),
        }
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.take() else {
            return;
        };
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
        let name = self.name.read(cx).text().trim().to_owned();
        let library = Sonora::global(cx).library.clone();

        match edit {
            Edit::MixedCreate if !name.is_empty() => {
                let result = library.update(cx, |library, cx| {
                    match library.create_mixed_playlist(&name) {
                        Ok(_playlist_id) => {
                            cx.notify();
                            true
                        }
                        Err(error) => {
                            eprintln!("Failed to create Sonora mixed playlist: {error:#}");
                            Toasts::show(Outcome::Failed, "toast-playlist-failed", cx);
                            false
                        }
                    }
                });
                if !result {
                    self.edit = Some(Edit::MixedCreate);
                }
            },
            Edit::Create { addition, shelf } if !name.is_empty() => {
                library.update(cx, |library, cx| {
                    library.create_playlist(name, addition, shelf, cx);
                })
            }
            Edit::Details(playlist) => {
                let renamed = (!name.is_empty() && name != playlist.name).then_some(name);
                let cover = std::mem::replace(&mut self.cover, CoverEdit::Keep);
                library.update(cx, |library, cx| {
                    library.edit_playlist(playlist.id, renamed, cover, cx);
                })
            }
            Edit::MixedDetails(playlist) => {
                let renamed = (!name.is_empty() && name != playlist.name).then_some(name);
                let cover = std::mem::replace(&mut self.cover, CoverEdit::Keep);
                let retry_cover = cover.clone();
                let result = library.update(cx, |library, cx| {
                    let success = match library.edit_mixed_playlist(&playlist.id, renamed, cover) {
                        Ok(()) => true,
                        Err(error) => {
                            eprintln!("Failed to edit mixed playlist: {error:#}");
                            Toasts::show(Outcome::Failed, "toast-playlist-failed", cx);
                            false
                        }
                    };
                    cx.notify();
                    success
                });
                if !result {
                    self.cover = retry_cover;
                    self.edit = Some(Edit::MixedDetails(playlist));
                }
            }
            Edit::Delete(playlist) => library.update(cx, |library, cx| {
                library.delete_playlist(playlist.id, cx);
            }),
            Edit::MixedDelete(playlist) => {
                let result = library.update(cx, |library, cx| {
                    match library.delete_mixed_playlist(&playlist.id) {
                        Ok(()) => {
                            cx.emit(LibraryEvent::PlaylistGone(playlist.id.clone()));
                            cx.notify();
                            true
                        }
                        Err(error) => {
                            eprintln!("Failed to delete mixed playlist: {error:#}");
                            Toasts::show(Outcome::Failed, "toast-playlist-failed", cx);
                            false
                        }
                    }
                });
                if !result {
                    self.edit = Some(Edit::MixedDelete(playlist));
                }
            },
            Edit::Again {
                playlist,
                track,
                leaving,
            } => library.update(cx, |library, cx| match leaving {
                Some(leaving) => library.move_to_playlist(playlist.id, track, leaving, cx),
                None => library.add_to_playlist(playlist.id, track, cx),
            }),
            _ => {}
        }
        cx.notify();
    }
}

fn plain(edit: &Edit) -> bool {
    matches!(edit, Edit::Delete(_) | Edit::MixedDelete(_) | Edit::Again { .. })
}

impl PlaylistEditor {
    /// The cover preview with its buttons beside the name field. The cover buttons show only
    /// where the provider takes a cover.
    /// The playlist's name as a form of one field. Enter and Escape go on to the dialog around it.
    fn name_form(&self, cx: &App) -> Form {
        Form::new("playlist-name-form").field(Field::new(&self.name, cx))
    }

    /// Where a blank new playlist goes, the streaming account or the local files. It shows only
    /// while both are there to take one, since songs already picked decide it for themselves.
    fn shelves(&self, edit: &Edit, cx: &mut Context<Self>) -> Option<Div> {
        let blank = match edit {
            Edit::Create { addition, .. } => addition.is_empty(),
            Edit::MixedCreate => true,
            _ => false,
        };
        if !blank {
            return None;
        }
        let session = Sonora::global(cx).session.read(cx);
        let provider = session
            .provider_name()
            .filter(|_| session.authenticated());
        let local_available = !session.local_paths().is_empty();
        let chosen_shelf = match edit {
            Edit::Create { shelf, .. } => Some(*shelf),
            Edit::MixedCreate => None,
            _ => None,
        };
        let is_mixed = matches!(edit, Edit::MixedCreate);
        let mut options = Vec::new();
        if let Some(provider) = provider {
            options.push((
                "playlist-shelf-streaming",
                SharedString::from(provider),
                Some(Shelf::Streaming),
                false,
            ));
        }
        if local_available {
            options.push((
                "playlist-shelf-local",
                t!("common-local-files"),
                Some(Shelf::Local),
                false,
            ));
        }
        options.push((
            "playlist-shelf-mixed",
            SharedString::from("Mixed"),
            None,
            true,
        ));
        let bar = TabBar::new("playlist-shelf")
            .name(t!("playlist-create-shelf"))
            .flex_none()
            .items(options.into_iter().map(|(id, label, shelf, mixed)| {
                Button::new(id)
                    .label(label)
                    .small()
                    .ghost()
                    .selected(if mixed { is_mixed } else { !is_mixed && shelf == chosen_shelf })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if mixed {
                            this.choose_mixed(cx);
                        } else if let Some(shelf) = shelf {
                            this.choose_shelf(shelf, cx);
                        }
                    }))
            }));
        // The modal sets each child in a block that would stretch the bar to its full width.
        Some(div().flex().child(bar))
    }

    /// The other ways to start a blank new playlist, from a playlist file or from a folder of
    /// music. Both land on the local shelf, so they show only once a music folder is there. They
    /// take a row of their own that wraps, so a long translation never squeezes the title.
    fn imports(&self, edit: &Edit, cx: &mut Context<Self>) -> Option<Div> {
        let Edit::Create { addition, .. } = edit else {
            return None;
        };
        let configured = !Sonora::global(cx).session.read(cx).local_paths().is_empty();
        if !addition.is_empty() || !configured {
            return None;
        }
        let import = |id: &'static str, icon: &'static str, label, run: fn(&mut App)| {
            Button::new(id)
                .outline()
                .small()
                .icon(icon)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close(window, cx);
                    run(cx);
                }))
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(import(
                    "import-playlist",
                    "icons/file-music.svg",
                    t!("menu-import-playlist"),
                    crate::shared::local::import_playlist,
                ))
                .child(import(
                    "playlist-from-folder",
                    "icons/folder-open.svg",
                    t!("menu-playlist-from-folder"),
                    crate::shared::local::playlist_from_folder,
                )),
        )
    }

    fn details(&self, playlist: &Playlist, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let covers = matches!(self.edit.as_ref(), Some(Edit::MixedDetails(_)))
            || Sonora::global(cx)
                .session
                .read(cx)
                .capabilities_of(Shelf::of(&playlist.id))
                .playlist_covers;
        let removable = self.cover != CoverEdit::Remove;
        div()
            .flex()
            .gap(theme.metrics.pad)
            .child(
                Artwork::new(self.preview(playlist, cx))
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
                    .child(self.name_form(cx))
                    .when(covers, |column| {
                        column.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    Button::new("choose-playlist-cover")
                                        .outline()
                                        .small()
                                        .icon("icons/image.svg")
                                        .label(t!("playlist-cover-choose"))
                                        .disabled(self.picking.is_some())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.choose_cover(cx)),
                                        ),
                                )
                                .when(removable, |row| {
                                    row.child(
                                        Button::new("remove-playlist-cover")
                                            .ghost()
                                            .small()
                                            .icon("icons/image-off.svg")
                                            .label(t!("playlist-cover-remove"))
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.remove_cover(cx)),
                                            ),
                                    )
                                }),
                        )
                    }),
            )
    }
}

impl Render for PlaylistEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(edit) = self.edit.clone() else {
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let deleting = matches!(edit, Edit::Delete(_) | Edit::MixedDelete(_));
        let asking = plain(&edit);
        let title = match &edit {
            Edit::Create { .. } | Edit::MixedCreate => t!("playlist-create-title"),
            Edit::Details(_) | Edit::MixedDetails(_) => t!("playlist-edit-title"),
            Edit::Delete(_) | Edit::MixedDelete(_) => t!("playlist-delete-title"),
            Edit::Again { .. } => t!("playlist-again-title"),
        };
        // A blank new playlist can come from a playlist file or a folder of music instead, both
        // of which the local shelf reads, so it is offered only once a music folder is there.
        let blank = matches!(&edit, Edit::Create { addition, .. } if addition.is_empty())
            || matches!(&edit, Edit::MixedCreate);
        let configured = !Sonora::global(cx).session.read(cx).local_paths().is_empty();
        let import = (blank && configured).then(|| {
            Button::new("import-playlist")
                .ghost()
                .small()
                .icon("icons/file-music.svg")
                .label(t!("menu-import-playlist"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close(window, cx);
                    crate::shared::local::import_playlist(cx);
                }))
        });
        let shelves = self.shelves(&edit, cx);
        let imports = self.imports(&edit, cx);
        let detail = match &edit {
            Edit::Delete(playlist) => Some(t!("confirm-delete-named", name = &playlist.name)),
            Edit::MixedDelete(playlist) => Some(t!("confirm-delete-named", name = &playlist.name)),
            Edit::Again { playlist, .. } => {
                Some(t!("playlist-again-confirm", name = &playlist.name))
            }
            _ => None,
        };

        div()
            .absolute()
            .inset_0()
            .key_context(FORM_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Submit, window, cx| {
                cx.stop_propagation();
                this.apply(window, cx);
            }))
            .child(
                Modal::new("playlist-editor", title)
                    .w(theme.metrics.cover * 2.8)
                    .when_some(detail, Modal::detail)
                    .when_some(shelves, Modal::child)
                    .map(|modal| match &edit {
                        Edit::Details(playlist) | Edit::MixedDetails(playlist) => modal.child(self.details(playlist, cx)),
                        _ if asking => modal,
                        _ => modal.child(self.name_form(cx)),
                    })
                    .when_some(imports, Modal::child)
					.when_some(import, Modal::action)
                    .action(
                        Button::new("cancel-playlist-edit")
                            .ghost()
                            .label(t!("common-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .action(
                        Button::new("apply-playlist-edit")
                            .when_else(
                                deleting,
                                |button| button.destructive(),
                                |button| button.primary(),
                            )
                            .label(match &edit {
                                Edit::Delete(_) | Edit::MixedDelete(_) => t!("common-delete"),
                                Edit::Again { .. } => t!("playlist-again-add"),
                                _ => t!("common-save"),
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    )
                    .on_dismiss(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .into_any_element()
    }
}
