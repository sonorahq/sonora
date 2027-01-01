use gpui::{
    App, AppContext as _, Bounds, DEFAULT_WINDOW_SIZE, Global, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowKind, WindowOptions,
};
use state::{DynamicIslandPlace, Sonora};
use ui::ActiveTheme as _;
use views::IslandWindow;

#[cfg(windows)]
mod clip;

/// Reserves the island until GPUI publishes its handle in `cx.windows()` or the open fails.
struct Opening;

impl Global for Opening {}

/// Keeps the desktop Dynamic Island open while a song is playing and the island is set to float
/// on the desktop.
pub fn install(cx: &mut App) {
    let settings = Sonora::global(cx).settings.clone();
    let playback = Sonora::global(cx).playback.clone();
    cx.observe(&settings, |_, cx| sync(cx)).detach();
    cx.observe(&playback, |_, cx| sync(cx)).detach();
    cx.on_window_closed(|cx, _| cx.defer(sync)).detach();
    cx.defer(sync);
}

/// Closes the desktop island. Used when the last real window goes away and Sonora should quit.
pub fn close(cx: &mut App) {
    for window in island_windows(cx) {
        window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// Reconcile the desktop window with playback, settings and the remaining host windows.
pub fn sync(cx: &mut App) {
    if !wanted(cx) {
        close(cx);
    } else if !cx.has_global::<Opening>() && island_windows(cx).is_empty() {
        cx.set_global(Opening);
        open(cx);
    }
}

fn wanted(cx: &App) -> bool {
    let settings = Sonora::global(cx).settings.read(cx);
    if !settings.dynamic_island() || settings.dynamic_island_place() != DynamicIslandPlace::Desktop
    {
        return false;
    }
    if Sonora::global(cx).playback.read(cx).track().is_none() {
        return false;
    }
    host_open(cx) || tray_holds(cx)
}

fn host_open(cx: &App) -> bool {
    cx.windows().into_iter().any(|window| {
        window.downcast::<views::Root>().is_some()
            || window.downcast::<views::MiniPlayer>().is_some()
    })
}

fn tray_holds(cx: &App) -> bool {
    let settings = Sonora::global(cx).settings.read(cx);
    settings.tray_icon() && settings.close_to_tray()
}

fn island_windows(cx: &App) -> Vec<gpui::AnyWindowHandle> {
    cx.windows()
        .into_iter()
        .filter(|window| window.downcast::<IslandWindow>().is_some())
        .collect()
}

fn open(cx: &mut App) {
    let display = cx
        .primary_display()
        .or_else(|| cx.active_display())
        .or_else(|| cx.displays().into_iter().next());
    let area = display
        .as_ref()
        .map(|display| display.visible_bounds())
        .unwrap_or_else(|| Bounds::new(Default::default(), DEFAULT_WINDOW_SIZE));
    let bounds = IslandWindow::initial_bounds(area, cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: display.map(|display| display.id()),
            // GPUI's transparent Windows background enables a rectangular accent behind the
            // swap chain. The native region already cuts out everything outside the island.
            window_background: match cfg!(windows) {
                true => WindowBackgroundAppearance::Opaque,
                false => WindowBackgroundAppearance::Transparent,
            },
            kind: WindowKind::PopUp,
            focus: false,
            is_movable: true,
            app_owns_titlebar_drag: true,
            is_resizable: false,
            is_minimizable: false,
            titlebar: None,
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some(crate::assets::app_id().into()),
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title(&i18n::t!("island-window-title"));
            window.set_rem_size(cx.theme().font_size);
            #[cfg(windows)]
            {
                window.set_zoom(Sonora::global(cx).settings.read(cx).interface_scale(), cx);
                let clip = clip::new(window);
                cx.new(|cx| IslandWindow::new(cx, clip))
            }
            #[cfg(not(windows))]
            cx.new(IslandWindow::new)
        },
    );
    cx.spawn(async move |cx| {
        let result = opened.await;
        cx.try_update(|cx| {
            cx.remove_global::<Opening>();
            // Playback or placement may have changed while the window was opening.
            match result {
                Ok(_) => sync(cx),
                Err(error) => log::error!("window: cannot open the Dynamic Island: {error:#}"),
            }
        })
        .ok();
    })
    .detach();
}
