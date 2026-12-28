use std::collections::BTreeMap;

use gpui::{App, Global, KeyBinding, KeyDownEvent, Window, actions};
use ui::{
    Activate, Backspace, BackspaceToStart, BackspaceWord, Copy, Cut, Delete, DeleteToEnd,
    DeleteWord, Deselect, Dismiss, End, FORM_CONTEXT, Home, INPUT_CONTEXT, Left, MENU_CONTEXT,
    MoveRowDown, MoveRowUp, NextField, PageDown, PageUp, Paste, PreviousField, Remove, Right,
    SelectAll, SelectAllRows, SelectEnd, SelectFirst, SelectHome, SelectLast, SelectLeft,
    SelectNext, SelectPrevious, SelectRight, SelectWordLeft, SelectWordRight, ShowCharacterPalette,
    Space, Submit, TABLE_CONTEXT, WordLeft, WordRight,
};

mod shortcuts;
mod throttle;

pub use shortcuts::{
    Section, Shortcut, assign, clear, keystroke_of, reset, shortcut, shortcuts, shown,
};
pub use throttle::Throttle;

actions!(
    sonora,
    [
        Quit,
        SignOut,
        Refresh,
        TogglePlayback,
        SongPrevious,
        SongNext,
        VolumeUp,
        VolumeDown,
        SeekBack,
        SeekForward,
        ToggleShuffle,
        ToggleRepeat,
        CycleRepeat,
        NavigateBack,
        NavigateForward,
        OpenFilter,
        OpenSearch,
        OpenSettings,
        OpenMiniPlayer,
        ShowMainWindow,
        OpenHome,
        OpenHistory,
        OpenSongs,
        OpenAlbums,
        OpenArtists,
        OpenPlaylists,
        OpenRadio,
        ToggleFullscreen,
        ToggleQueue,
        ToggleLyrics,
        ToggleSidebar,
        TogglePowerbar,
        PowerbarDetails,
        PowerbarQueue,
        SearchQueue,
        ShowMembers,
        ToggleComments,
        CloseWindow,
        MinimizeWindow,
        ZoomWindow,
        ToggleWindowFullscreen,
        Hide,
        HideOthers,
        ShowAll,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
        Undo,
        Redo,
        ZoomIn,
        ZoomOut,
        ZoomReset
    ]
);

pub const WORKSPACE_CONTEXT: &str = "Workspace";
/// The context of the cover viewer, open above an album, playlist or artist page.
pub const COVER_VIEWER_CONTEXT: &str = "CoverViewer";
pub const SEARCH_CONTEXT: &str = "Search";
pub const POWERBAR_CONTEXT: &str = "Powerbar";
/// The context of an open list of checkboxes, where Space ticks the row under the cursor and
/// Enter keeps what is ticked.
pub const CHECKLIST_CONTEXT: &str = "Checklist";
/// The context of the open page filter, the field `/` drops into. The keys a single-line field
/// has no use for walk the list the page shows, so what the query narrowed can be picked and
/// played without the query being left behind.
pub const FILTER_CONTEXT: &str = "Filter";

/// GPUI also matches the character produced by a key, which can select the other search
/// command on a different layout. Match search letters in [`search_key_down`] instead.
struct SearchKeys(Vec<KeyBinding>);

impl Global for SearchKeys {}

/// Installs the current shortcuts, including any changes made in Settings.
pub fn bind_keys(overrides: &BTreeMap<String, Vec<String>>, cx: &mut App) {
    let mut keys = bindings(overrides, cx);
    let search = keys
        .extract_if(.., |binding| {
            let action = binding.action().as_any();
            if !action.is::<OpenSearch>() && !action.is::<TogglePowerbar>() {
                return false;
            }
            let key = binding.keystrokes()[0].inner();
            (key.modifiers.control || key.modifiers.platform)
                && key.key.parse::<char>().is_ok_and(char::is_alphabetic)
        })
        .collect();
    cx.set_global(SearchKeys(search));
    cx.bind_keys(keys);
}

/// Runs after focused controls have had their turn, so macOS text fields keep Ctrl-F and Ctrl-K.
pub fn search_key_down(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let pressed = &event.keystroke;
    if event.prefer_character_input || !(pressed.modifiers.control || pressed.modifiers.platform) {
        return;
    }
    let Some(keys) = cx.try_global::<SearchKeys>() else {
        return;
    };
    if let Some(binding) = keys.0.iter().rev().find(|binding| {
        let bound = binding.keystrokes()[0].inner();
        bound.key == pressed.key && bound.modifiers == pressed.modifiers
    }) {
        window.dispatch_action(binding.action().boxed_clone(), cx);
        cx.stop_propagation();
    }
}

/// Every key binding, in precedence order: GPUI prefers the deepest matching context and,
/// within one, the binding registered last, so the macOS set at the end overrides the shared one.
/// The shortcuts come before the shared set so that a key the page takes for a list, such as
/// Up and Down, keeps the list's binding when both match. Once the list lets the key go, GPUI
/// tries the next binding, which is how the arrow keys reach the volume and seek shortcuts.
/// `overrides` holds the keys the user chose for shortcuts under Settings, Keybinds, by
/// shortcut id. A shortcut missing from it keeps its defaults, and an empty list unbinds it.
fn bindings(overrides: &BTreeMap<String, Vec<String>>, cx: &App) -> Vec<KeyBinding> {
    let mut bindings = shortcuts::bindings(overrides, cx);
    bindings.extend(shared());
    if cfg!(target_os = "macos") {
        bindings.extend(macos());
    }
    bindings
}

/// Where the keys walk the list a page shows: on the page itself, away from any text field,
/// menu, form, table or search of its own, each of which answers them first.
fn browsing() -> String {
    format!(
        "{WORKSPACE_CONTEXT} && !{INPUT_CONTEXT} && !{MENU_CONTEXT} && !{FORM_CONTEXT} && !{TABLE_CONTEXT} && !{SEARCH_CONTEXT}"
    )
}

/// The fixed bindings every platform gets: quitting, equalizer undo, lists, menus, search, forms
/// and text editing. Both `cmd-` and `ctrl-` are registered for each shortcut.
fn shared() -> Vec<KeyBinding> {
    let editing = Some(INPUT_CONTEXT);
    let away_from_text = format!("{WORKSPACE_CONTEXT} && !{INPUT_CONTEXT}");
    let table = Some(TABLE_CONTEXT);
    let form = Some(FORM_CONTEXT);
    let menu = Some(MENU_CONTEXT);
    let search = Some(SEARCH_CONTEXT);
    let filter = Some(FILTER_CONTEXT);
    let browsing = browsing();
    let results = format!("{SEARCH_CONTEXT} && !{INPUT_CONTEXT}");
    let typing = format!("{SEARCH_CONTEXT} > {INPUT_CONTEXT}");

    vec![
        KeyBinding::new("down", SelectNext, table),
        KeyBinding::new("up", SelectPrevious, table),
        KeyBinding::new("shift-down", SelectNext, table),
        KeyBinding::new("shift-up", SelectPrevious, table),
        KeyBinding::new("pagedown", PageDown, table),
        KeyBinding::new("pageup", PageUp, table),
        KeyBinding::new("shift-pagedown", PageDown, table),
        KeyBinding::new("shift-pageup", PageUp, table),
        KeyBinding::new("home", SelectFirst, table),
        KeyBinding::new("end", SelectLast, table),
        KeyBinding::new("shift-home", SelectFirst, table),
        KeyBinding::new("shift-end", SelectLast, table),
        KeyBinding::new("cmd-a", SelectAllRows, table),
        KeyBinding::new("ctrl-a", SelectAllRows, table),
        KeyBinding::new("enter", Activate, table),
        KeyBinding::new("delete", Remove, table),
        KeyBinding::new("escape", Deselect, table),
        KeyBinding::new("alt-up", MoveRowUp, table),
        KeyBinding::new("alt-down", MoveRowDown, table),
        KeyBinding::new("down", SelectNext, Some(&browsing)),
        KeyBinding::new("up", SelectPrevious, Some(&browsing)),
        KeyBinding::new("shift-down", SelectNext, Some(&browsing)),
        KeyBinding::new("shift-up", SelectPrevious, Some(&browsing)),
        KeyBinding::new("pagedown", PageDown, Some(&browsing)),
        KeyBinding::new("pageup", PageUp, Some(&browsing)),
        KeyBinding::new("shift-pagedown", PageDown, Some(&browsing)),
        KeyBinding::new("shift-pageup", PageUp, Some(&browsing)),
        KeyBinding::new("home", SelectFirst, Some(&browsing)),
        KeyBinding::new("end", SelectLast, Some(&browsing)),
        KeyBinding::new("shift-home", SelectFirst, Some(&browsing)),
        KeyBinding::new("shift-end", SelectLast, Some(&browsing)),
        KeyBinding::new("cmd-a", SelectAllRows, Some(&browsing)),
        KeyBinding::new("ctrl-a", SelectAllRows, Some(&browsing)),
        KeyBinding::new("enter", Activate, Some(&browsing)),
        KeyBinding::new("delete", Remove, Some(&browsing)),
        KeyBinding::new("escape", Deselect, Some(&browsing)),
        KeyBinding::new("down", SelectNext, filter),
        KeyBinding::new("up", SelectPrevious, filter),
        KeyBinding::new("shift-down", SelectNext, filter),
        KeyBinding::new("shift-up", SelectPrevious, filter),
        KeyBinding::new("pagedown", PageDown, filter),
        KeyBinding::new("pageup", PageUp, filter),
        KeyBinding::new("shift-pagedown", PageDown, filter),
        KeyBinding::new("shift-pageup", PageUp, filter),
        KeyBinding::new("enter", Activate, filter),
        KeyBinding::new("down", SelectNext, search),
        KeyBinding::new("up", SelectPrevious, search),
        KeyBinding::new("left", SelectLeft, Some(&results)),
        KeyBinding::new("right", SelectRight, Some(&results)),
        KeyBinding::new("enter", Activate, Some(&results)),
        KeyBinding::new("shift-enter", SearchQueue, Some(&results)),
        KeyBinding::new("escape", Deselect, Some(&results)),
        KeyBinding::new("enter", Submit, Some(&typing)),
        KeyBinding::new("shift-enter", SearchQueue, Some(&typing)),
        KeyBinding::new("down", SelectNext, menu),
        KeyBinding::new("up", SelectPrevious, menu),
        KeyBinding::new("tab", SelectNext, menu),
        KeyBinding::new("shift-tab", SelectPrevious, menu),
        KeyBinding::new("enter", Submit, menu),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("down", SelectNext, Some(POWERBAR_CONTEXT)),
        KeyBinding::new("up", SelectPrevious, Some(POWERBAR_CONTEXT)),
        KeyBinding::new("enter", Submit, Some(POWERBAR_CONTEXT)),
        KeyBinding::new("shift-enter", PowerbarQueue, Some(POWERBAR_CONTEXT)),
        KeyBinding::new("ctrl-enter", PowerbarDetails, Some(POWERBAR_CONTEXT)),
        KeyBinding::new("cmd-enter", PowerbarDetails, Some(POWERBAR_CONTEXT)),
        KeyBinding::new("cmd-z", Undo, Some(&away_from_text)),
        KeyBinding::new("ctrl-z", Undo, Some(&away_from_text)),
        KeyBinding::new("shift-cmd-z", Redo, Some(&away_from_text)),
        KeyBinding::new("shift-ctrl-z", Redo, Some(&away_from_text)),
        KeyBinding::new("ctrl-y", Redo, Some(&away_from_text)),
        KeyBinding::new("escape", Dismiss, Some(WORKSPACE_CONTEXT)),
        KeyBinding::new("backspace", Backspace, editing),
        KeyBinding::new("ctrl-backspace", BackspaceWord, editing),
        KeyBinding::new("delete", Delete, editing),
        KeyBinding::new("ctrl-delete", DeleteWord, editing),
        KeyBinding::new("left", Left, editing),
        KeyBinding::new("right", Right, editing),
        KeyBinding::new("ctrl-left", WordLeft, editing),
        KeyBinding::new("ctrl-right", WordRight, editing),
        KeyBinding::new("shift-left", SelectLeft, editing),
        KeyBinding::new("shift-right", SelectRight, editing),
        KeyBinding::new("shift-ctrl-left", SelectWordLeft, editing),
        KeyBinding::new("shift-ctrl-right", SelectWordRight, editing),
        KeyBinding::new("home", Home, editing),
        KeyBinding::new("end", End, editing),
        KeyBinding::new("cmd-left", Home, editing),
        KeyBinding::new("cmd-right", End, editing),
        KeyBinding::new("shift-home", SelectHome, editing),
        KeyBinding::new("shift-end", SelectEnd, editing),
        KeyBinding::new("shift-cmd-left", SelectHome, editing),
        KeyBinding::new("shift-cmd-right", SelectEnd, editing),
        KeyBinding::new("cmd-a", SelectAll, editing),
        KeyBinding::new("ctrl-a", SelectAll, editing),
        KeyBinding::new("cmd-v", Paste, editing),
        KeyBinding::new("ctrl-v", Paste, editing),
        KeyBinding::new("cmd-c", Copy, editing),
        KeyBinding::new("ctrl-c", Copy, editing),
        KeyBinding::new("cmd-x", Cut, editing),
        KeyBinding::new("ctrl-x", Cut, editing),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, editing),
        KeyBinding::new("space", Space, editing),
        KeyBinding::new("escape", Dismiss, editing),
        KeyBinding::new("enter", Submit, form),
        KeyBinding::new("escape", Dismiss, form),
        KeyBinding::new("tab", NextField, form),
        KeyBinding::new("shift-tab", PreviousField, form),
        KeyBinding::new("space", Activate, Some(CHECKLIST_CONTEXT)),
        KeyBinding::new("enter", Submit, Some(CHECKLIST_CONTEXT)),
        KeyBinding::new("+", ZoomIn, Some(COVER_VIEWER_CONTEXT)),
        KeyBinding::new("=", ZoomIn, Some(COVER_VIEWER_CONTEXT)),
        KeyBinding::new("-", ZoomOut, Some(COVER_VIEWER_CONTEXT)),
        KeyBinding::new("0", ZoomReset, Some(COVER_VIEWER_CONTEXT)),
    ]
}

/// What a Mac user expects on top of the shared set: the standard window and application
/// shortcuts, and the Cocoa text-field conventions, `alt` for words, `cmd` for the line and the
/// Emacs control keys.
fn macos() -> Vec<KeyBinding> {
    let editing = Some(INPUT_CONTEXT);
    let table = Some(TABLE_CONTEXT);
    let browsing = browsing();

    vec![
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("alt-left", WordLeft, editing),
        KeyBinding::new("alt-right", WordRight, editing),
        KeyBinding::new("shift-alt-left", SelectWordLeft, editing),
        KeyBinding::new("shift-alt-right", SelectWordRight, editing),
        KeyBinding::new("alt-backspace", BackspaceWord, editing),
        KeyBinding::new("alt-delete", DeleteWord, editing),
        KeyBinding::new("cmd-backspace", BackspaceToStart, editing),
        KeyBinding::new("cmd-delete", DeleteToEnd, editing),
        KeyBinding::new("cmd-up", Home, editing),
        KeyBinding::new("cmd-down", End, editing),
        KeyBinding::new("shift-cmd-up", SelectHome, editing),
        KeyBinding::new("shift-cmd-down", SelectEnd, editing),
        KeyBinding::new("cmd-up", SelectFirst, table),
        KeyBinding::new("cmd-down", SelectLast, table),
        KeyBinding::new("shift-cmd-up", SelectFirst, table),
        KeyBinding::new("shift-cmd-down", SelectLast, table),
        KeyBinding::new("cmd-up", SelectFirst, Some(&browsing)),
        KeyBinding::new("cmd-down", SelectLast, Some(&browsing)),
        KeyBinding::new("shift-cmd-up", SelectFirst, Some(&browsing)),
        KeyBinding::new("shift-cmd-down", SelectLast, Some(&browsing)),
        KeyBinding::new("ctrl-a", Home, editing),
        KeyBinding::new("ctrl-e", End, editing),
        KeyBinding::new("ctrl-b", Left, editing),
        KeyBinding::new("ctrl-f", Right, editing),
        KeyBinding::new("ctrl-h", Backspace, editing),
        KeyBinding::new("ctrl-d", Delete, editing),
        KeyBinding::new("ctrl-k", DeleteToEnd, editing),
    ]
}

#[cfg(test)]
mod tests {
    use gpui::prelude::*;
    use gpui::{Context, TestAppContext, Window, div};

    use super::*;

    /// Records which actions reach a focused field with the window's search shortcuts.
    struct Searches {
        focus: gpui::FocusHandle,
        actions: Vec<&'static str>,
    }

    impl Render for Searches {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .on_key_down(search_key_down)
                .on_action(cx.listener(|this, _: &OpenSearch, _, _| this.actions.push("search")))
                .on_action(cx.listener(|this, _: &TogglePowerbar, _, _| this.actions.push("quick")))
                .child(
                    div()
                        .track_focus(&self.focus)
                        .key_context(INPUT_CONTEXT)
                        .on_action(cx.listener(|this, _: &Right, _, _| this.actions.push("right")))
                        .on_action(
                            cx.listener(|this, _: &DeleteToEnd, _, _| this.actions.push("delete")),
                        ),
                )
        }
    }

    #[gpui::test]
    fn search_follows_the_key_and_modifiers_not_the_typed_character(cx: &mut TestAppContext) {
        cx.update(|cx| bind_keys(&BTreeMap::new(), cx));
        let (searches, mut cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Searches {
                focus,
                actions: Vec::new(),
            }
        });
        cx.simulate_keystrokes("cmd-f->k cmd-k->λ cmd-shift-f cmd-shift-g->f cmd-j->k");
        searches.update(&mut cx, |seen, _| {
            assert_eq!(seen.actions, ["search", "quick"]);
            seen.actions.clear();
        });

        cx.simulate_keystrokes("ctrl-f ctrl-k");
        searches.update(&mut cx, |seen, _| {
            if cfg!(target_os = "macos") {
                assert_eq!(seen.actions, ["right", "delete"]);
            } else {
                assert_eq!(seen.actions, ["search", "quick"]);
            }
            seen.actions.clear();
        });

        let mut keys = BTreeMap::new();
        assign(&mut keys, "open-search", "ctrl-g");
        clear(&mut keys, "toggle-powerbar");
        cx.update(|_, cx| {
            cx.clear_key_bindings();
            bind_keys(&keys, cx);
        });
        cx.simulate_keystrokes("cmd-f cmd-k ctrl-x->g");
        searches.read_with(&cx, |seen, _| assert!(seen.actions.is_empty()));
        cx.simulate_keystrokes("ctrl-g->م");
        searches.read_with(&cx, |seen, _| assert_eq!(seen.actions, ["search"]));
    }
}
