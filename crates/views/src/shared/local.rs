use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{App, ElementId, PathPromptOptions};
use i18n::t;
use music::Playlist;
use state::{Outcome, Sonora, Toasts};
use ui::{Button, Vacancy};

use crate::chrome::Chrome;

/// The extension an exported playlist is saved with, read as UTF-8 by every player.
const PLAYLIST_EXTENSION: &str = "m3u8";

pub(crate) fn choose_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .label(t!("settings-choose-folder"))
        .on_click(|_, _, cx| choose_folder(cx))
}

/// The page shown while no local folder is set up. It fills its parent and centres itself in
/// the part the player bar leaves uncovered.
pub(crate) fn unconfigured(id: impl Into<ElementId>, cx: &App) -> Vacancy {
    let id: ElementId = id.into();
    Vacancy::new(t!("library-local-unconfigured"))
        .size_full()
        .pb(Chrome::bottom(cx))
        .spoken((id.clone(), "caption"))
        .icon("icons/folder-plus.svg")
        .action(choose_button(id).secondary())
}

pub(crate) fn choose_folder(cx: &mut App) {
    prompt_folder(None, cx);
}

/// Chooses the folders for a local-only run and calls `then` once the app has switched to it.
/// Cancelling leaves the provider selection intact.
pub(crate) fn choose_offline_folder(then: fn(&mut App), cx: &mut App) {
    prompt_folder(Some(then), cx);
}

/// Opens the shared folder picker. With `offline` it also switches the app to the local source
/// and calls that function afterwards.
fn prompt_folder(offline: Option<fn(&mut App)>, cx: &mut App) {
    let receiver = ui::Engaged::during(cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: true,
        prompt: None,
    }));
    let library = Sonora::global(cx).library.clone();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = receiver.await else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        if let Some(then) = offline {
            cx.update(|cx| {
                let session = Sonora::global(cx).session.clone();
                session.update(cx, |session, cx| session.use_local(cx));
                then(cx);
            });
        }
        library.update(cx, |library, cx| library.add_local_folders(paths, cx));
    })
    .detach();
}

/// Asks for an M3U or M3U8 file and reads it into a new local playlist.
pub(crate) fn import_playlist(cx: &mut App) {
    import_from(false, cx);
}

/// Asks for a folder of music and turns it, subfolders included, into a new local playlist.
pub(crate) fn playlist_from_folder(cx: &mut App) {
    import_from(true, cx);
}

/// Asks for one file, or one folder when `folder` is set, and passes it to `then`.
/// The two take separate dialogs, since Windows and the XDG portal pick only folders once
/// folders are allowed at all.
pub(crate) fn pick_path(
    folder: bool,
    subsystem: &'static str,
    then: impl FnOnce(PathBuf, &mut App) + 'static,
    cx: &mut App,
) {
    let receiver = ui::Engaged::during(cx.prompt_for_paths(PathPromptOptions {
        files: !folder,
        directories: folder,
        multiple: false,
        prompt: None,
    }));
    cx.spawn(async move |cx| {
        let path = match receiver.await {
            Ok(Ok(Some(paths))) => paths.into_iter().next(),
            Ok(Err(error)) => {
                log::warn!("{subsystem}: cannot open the file dialog: {error:#}");
                cx.update(|cx| Toasts::show(Outcome::Failed, "toast-file-dialog-failed", cx));
                None
            }
            _ => None,
        };
        if let Some(path) = path {
            cx.update(|cx| then(path, cx));
        }
    })
    .detach();
}

/// Asks where to save a file named `name` and passes the chosen path to `then`.
pub(crate) fn save_path(
    name: &str,
    subsystem: &'static str,
    then: impl FnOnce(PathBuf, &mut App) + 'static,
    cx: &mut App,
) {
    let directory = dirs::audio_dir()
        .or_else(dirs::document_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let receiver = ui::Engaged::during(cx.prompt_for_new_path(&directory, Some(name)));
    cx.spawn(async move |cx| {
        let path = match receiver.await {
            Ok(Ok(path)) => path,
            Ok(Err(error)) => {
                log::warn!("{subsystem}: cannot open the file dialog: {error:#}");
                cx.update(|cx| Toasts::show(Outcome::Failed, "toast-file-dialog-failed", cx));
                None
            }
            Err(_) => None,
        };
        if let Some(path) = path {
            cx.update(|cx| then(path, cx));
        }
    })
    .detach();
}

fn import_from(folder: bool, cx: &mut App) {
    let library = Sonora::global(cx).library.clone();
    pick_path(
        folder,
        "library",
        move |path, cx| library.update(cx, |library, cx| library.import_playlist(path, cx)),
        cx,
    );
}

/// Asks where to save a local playlist and writes it there as M3U8.
pub(crate) fn export_playlist(playlist: Playlist, cx: &mut App) {
    let name = playlist
        .name
        .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
    let library = Sonora::global(cx).library.clone();
    save_path(
        &format!("{name}.{PLAYLIST_EXTENSION}"),
        "library",
        move |path, cx| {
            library.update(cx, |library, cx| {
                library.export_playlist(playlist.id, path, cx)
            });
        },
        cx,
    );
}
