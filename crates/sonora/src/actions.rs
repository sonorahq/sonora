use gpui::{App, Context, Global, Menu, MenuItem, OsAction};
use i18n::t;
use input::{
    CloseWindow, CycleRepeat, DecreaseFontSize, Hide, HideOthers, IncreaseFontSize, MinimizeWindow,
    OpenSettings, Quit, Redo, Refresh, ResetFontSize, SeekBack, SeekForward, ShowAll, SignOut,
    SongNext, SongPrevious, TogglePlayback, ToggleRepeat, ToggleShuffle, Undo, VolumeDown,
    VolumeUp, ZoomWindow,
};
use music::ItemId;
use router::Destination;
use state::{AppSettings, Equalizer, Shelf, Sonora};
use ui::{ActiveTheme as _, Copy, Cut, Look, Paste, SelectAll, Theme};

/// How far one font size shortcut moves the size, the same step as the buttons in Settings.
const FONT_STEP: f32 = 1.;

/// Present while a tray click closes the window, so Sonora stays in the tray even with close to
/// tray turned off.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct HidingToTray;

impl Global for HidingToTray {}

/// Closes the window into the tray. Sonora keeps running whatever the close to tray setting says,
/// since the tray it was hidden from brings it back.
#[cfg(target_os = "linux")]
pub fn hide_to_tray(cx: &mut App) {
    let Some(window) = cx
        .windows()
        .into_iter()
        .find(|window| window.downcast::<views::Root>().is_some())
    else {
        return;
    };
    cx.set_global(HidingToTray);
    window
        .update(cx, |_, window, _| window.remove_window())
        .ok();
}

pub fn register(lingers: bool, cx: &mut App) {
    bind_keys(cx);

    cx.on_action(|_: &input::OpenMiniPlayer, cx: &mut App| cx.defer(crate::open_mini_player));
    cx.on_action(|_: &input::ShowMainWindow, cx: &mut App| crate::show_window(cx));

    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &Hide, cx: &mut App| cx.hide());
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &HideOthers, cx: &mut App| cx.hide_other_apps());
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &ShowAll, cx: &mut App| cx.unhide_other_apps());

    cx.on_window_closed(move |cx, _| {
        let host_open = cx.windows().into_iter().any(|window| {
            window.downcast::<views::Root>().is_some()
                || window.downcast::<views::MiniPlayer>().is_some()
        });
        let hiding = cx.has_global::<HidingToTray>();
        let keep = lingers
            && (hiding || Sonora::global(cx).settings.read(cx).close_to_tray());
        // The desktop island is not a window the listener works in. Leaving it open after the
        // others close would keep Sonora running with nothing to quit from.
        if !host_open && !keep {
            crate::island::close(cx);
        }
        if !cx.windows().is_empty() {
            return;
        }
        let hiding = cx.has_global::<HidingToTray>();
        if hiding {
            cx.remove_global::<HidingToTray>();
        }
        let close_to_tray = hiding || Sonora::global(cx).settings.read(cx).close_to_tray();
        match lingers && close_to_tray {
            // Nothing draws a cover in the tray, so their pixels go until a window opens again.
            true => {
                ui::clear_artwork_cache(cx);
                crate::dock::show(false);
            }
            false => cx.quit(),
        }
    })
    .detach();

    cx.on_action(|_: &SignOut, cx: &mut App| {
        let session = Sonora::global(cx).session.clone();
        session.update(cx, |session, cx| session.sign_out(cx));
    });

    // Root handles Refresh whenever a window is open; this runs only without one (the macOS menu).
    cx.on_action(
        |_: &Refresh, cx: &mut App| match router::trail(cx).read(cx).current() {
            Destination::History | Destination::Stats => {
                let history = Sonora::global(cx).history.clone();
                history.update(cx, |history, cx| history.refresh(cx));
            }
            Destination::Releases => {
                let releases = Sonora::global(cx).releases.clone();
                releases.update(cx, |releases, cx| {
                    if !releases.is_loading() {
                        releases.reload(cx);
                    }
                });
            }
            at if !at.refreshes() => {}
            at => {
                let library = Sonora::global(cx).library.clone();
                library.update(cx, |library, cx| match at {
                    // a route keeps its id as text, read back here
                    Destination::Album(id) | Destination::Playlist(id) => {
                        library.refresh(Shelf::of(&ItemId::read(id.as_ref())), cx)
                    }
                    Destination::Library(_) => {
                        library.refresh(Shelf::Streaming, cx);
                        library.refresh(Shelf::Local, cx);
                    }
                    _ => library.refresh(Shelf::Streaming, cx),
                });
            }
        },
    );

    cx.on_action(|_: &TogglePlayback, cx: &mut App| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.toggle_play(cx));
    });

    cx.on_action(|_: &SongPrevious, cx: &mut App| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.previous(cx));
    });

    cx.on_action(|_: &SongNext, cx: &mut App| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.next(cx));
    });

    cx.on_action(|_: &VolumeUp, cx: &mut App| nudge_volume(cx, 1));
    cx.on_action(|_: &VolumeDown, cx: &mut App| nudge_volume(cx, -1));
    cx.on_action(|_: &SeekBack, cx: &mut App| skip(cx, false));
    cx.on_action(|_: &SeekForward, cx: &mut App| skip(cx, true));

    cx.on_action(|_: &ToggleShuffle, cx: &mut App| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.toggle_shuffle(cx));
    });

    cx.on_action(|_: &ToggleRepeat, cx: &mut App| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.toggle_repeat(cx));
    });

    cx.on_action(|_: &CycleRepeat, cx: &mut App| {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.cycle_repeat(cx));
    });

    cx.on_action(|_: &Undo, cx: &mut App| edit_equalizer(cx, Equalizer::undo));
    cx.on_action(|_: &Redo, cx: &mut App| edit_equalizer(cx, Equalizer::redo));

    cx.on_action(|_: &IncreaseFontSize, cx: &mut App| {
        change_font_size(cx, |settings, cx| {
            settings.set_font_size(settings.font_size() + FONT_STEP, cx)
        });
    });

    cx.on_action(|_: &DecreaseFontSize, cx: &mut App| {
        change_font_size(cx, |settings, cx| {
            settings.set_font_size(settings.font_size() - FONT_STEP, cx)
        });
    });

    cx.on_action(|_: &ResetFontSize, cx: &mut App| {
        change_font_size(cx, |settings, cx| settings.reset_font_size(cx));
    });

    cx.set_menus(menus());
}

/// Binds every key, with the shortcuts the user chose in settings, and binds them again whenever
/// those choices change, from settings or from a hand edit of `settings.toml`. The observer
/// clears every binding first, so it rebuilds the fixed ones too.
fn bind_keys(cx: &mut App) {
    let settings = Sonora::global(cx).settings.clone();
    let mut bound = settings.read(cx).keybinds().clone();
    cx.bind_keys(input::bindings(&bound, cx));
    cx.observe(&settings, move |settings, cx| {
        let chosen = settings.read(cx).keybinds();
        if *chosen == bound {
            return;
        }
        bound = chosen.clone();
        cx.clear_key_bindings();
        cx.bind_keys(input::bindings(&bound, cx));
        // the macOS menu bar reads its key equivalents when the menus are set
        cx.set_menus(menus());
    })
    .detach();
}

/// The menu bar. Only macOS draws one, so only macOS gets the Edit and Window menus and the
/// application-menu items Cocoa users expect; the other platforms keep the one Sonora menu.
fn menus() -> Vec<Menu> {
    let app = match cfg!(target_os = "macos") {
        true => vec![
            MenuItem::action(t!("app-settings"), OpenSettings),
            MenuItem::action(t!("mini-player-new"), input::OpenMiniPlayer),
            MenuItem::separator(),
            MenuItem::action(t!("app-refresh"), Refresh),
            MenuItem::action(t!("app-sign-out"), SignOut),
            MenuItem::separator(),
            MenuItem::action(t!("app-hide"), Hide),
            MenuItem::action(t!("app-hide-others"), HideOthers),
            MenuItem::action(t!("app-show-all"), ShowAll),
            MenuItem::separator(),
            MenuItem::action(t!("app-quit"), Quit),
        ],
        false => vec![
            MenuItem::action(t!("mini-player-new"), input::OpenMiniPlayer),
            MenuItem::action(t!("app-refresh"), Refresh),
            MenuItem::action(t!("app-sign-out"), SignOut),
            MenuItem::separator(),
            MenuItem::action(t!("app-quit"), Quit),
        ],
    };
    let mut menus = vec![Menu {
        name: "Sonora".into(),
        disabled: false,
        items: app,
    }];
    if cfg!(target_os = "macos") {
        menus.push(Menu {
            name: t!("app-edit"),
            disabled: false,
            items: vec![
                MenuItem::os_action(t!("common-cut"), Cut, OsAction::Cut),
                MenuItem::os_action(t!("common-copy"), Copy, OsAction::Copy),
                MenuItem::os_action(t!("common-paste"), Paste, OsAction::Paste),
                MenuItem::os_action(t!("app-select-all"), SelectAll, OsAction::SelectAll),
            ],
        });
        menus.push(Menu {
            name: t!("app-window"),
            disabled: false,
            items: vec![
                MenuItem::action(t!("app-close-window"), CloseWindow),
                MenuItem::action(t!("app-minimize"), MinimizeWindow),
                MenuItem::action(t!("app-zoom"), ZoomWindow),
            ],
        });
    }
    menus
}

/// Turns the volume by `steps` notches, the same step the volume wheel takes.
fn nudge_volume(cx: &mut App, steps: i8) {
    let playback = Sonora::global(cx).playback.clone();
    playback.update(cx, |playback, cx| playback.nudge_volume(steps, cx));
}

/// Moves 5 seconds forward or back through the track, the same step as the media keys.
fn skip(cx: &mut App, forward: bool) {
    let playback = Sonora::global(cx).playback.clone();
    playback.update(cx, |playback, cx| playback.skip(forward, cx));
}

/// Runs `edit` on the equalizer while its screen is the one shown, the only place undo applies.
fn edit_equalizer(cx: &mut App, edit: fn(&mut Equalizer, &mut Context<Equalizer>)) {
    if router::trail(cx).read(cx).current() == Destination::Equalizer {
        let equalizer = Sonora::global(cx).equalizer.clone();
        equalizer.update(cx, edit);
    }
}

/// Applies `change` to the saved font size and redraws with it, keeping the cover tint the
/// theme already wears so a shortcut does not undo the adaptive palette.
fn change_font_size(
    cx: &mut App,
    change: impl FnOnce(&mut AppSettings, &mut Context<AppSettings>),
) {
    let settings = Sonora::global(cx).settings.clone();
    settings.update(cx, change);
    let (tint, tint_secondary) = (cx.theme().tint, cx.theme().tint_secondary);
    let (look, overrides) = {
        let settings = settings.read(cx);
        (
            Look {
                tint,
                tint_secondary,
                ..settings.look()
            },
            settings.theme_overrides(),
        )
    };
    Theme::set(look, &overrides, cx);
}
