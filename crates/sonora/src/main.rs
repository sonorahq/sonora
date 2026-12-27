#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
#[cfg(windows)]
mod app_icon;
#[macro_use]
mod assets;
mod console;
mod dock;
#[cfg(target_os = "macos")]
mod gestures;
mod http;
mod logging;
mod memory;
mod single;
#[cfg(windows)]
mod thumbbar;
mod tray;
#[cfg(windows)]
mod window_title;
#[cfg(target_os = "linux")]
mod x11_icon;

use std::path::PathBuf;
use std::process::{ExitCode, exit};
use std::sync::Arc;
use std::time::Duration;

use cli::commands::CommandType;
use gpui::{
    App, AppContext as _, Bounds, Pixels, QuitMode, Size, TitlebarOptions, WindowBounds,
    WindowKind, WindowOptions, point, px, size,
};
use music::link::Linked;
use music::{ItemId, LyricsProvider};
use router::{Destination, Screen};
use state::{Opened, Origin, Outcome, Sonora, Toasts};
use ui::ActiveTheme as _;
use ui::ThemeKind;
use views::{MiniPlayer, Root};

const LEAST_SIZE: Size<Pixels> = size(px(480.), px(400.));
const FIRST_SIZE: Size<Pixels> = size(px(920.), px(640.));
/// Some file managers launch a fresh process per selected file instead of one with every path,
/// so a multi-file "Open With" arrives here as several single-file hand-offs within milliseconds
/// of each other. The first one plays at once and the rest join its queue. This is how long the
/// burst has to stay quiet before it's considered over, so every file lands in one queue
/// instead of racing the others in.
const OPEN_COALESCE: Duration = Duration::from_millis(250);
/// How long quitting waits for Spotify to answer a sign-in renewal. Windows ends an app that takes
/// more than five seconds to close as the computer shuts down.
const RENEWAL_WAIT: Duration = Duration::from_secs(3);
/// What makes a smaller copy of a cover from each provider's image server. Each answers only for
/// the urls its own provider hands out, so at most one of them rewrites any url.
const THUMBNAILS: [fn(&str, u32) -> Option<String>; 8] = [
    spotify::SpotifyProvider::thumbnail_at,
    apple::AppleProvider::thumbnail_at,
    youtube::YouTubeProvider::thumbnail_at,
    tidal::TidalProvider::thumbnail_at,
    deezer::DeezerProvider::thumbnail_at,
    jellyfin::JellyfinProvider::thumbnail_at,
    plex::PlexProvider::thumbnail_at,
    subsonic::SubsonicProvider::thumbnail_at,
];

fn main() -> ExitCode {
    memory::tune();
    // The services Sonora talks to hear the version of this app, not that of the shared crates.
    agent::introduce(env!("CARGO_PKG_VERSION"));
    if let Some(code) = webview::probed() {
        exit(code);
    }
    // The Widevine host is this executable started again by the app. It must not claim the
    // instance socket, write the app's log file or start a runtime or a window.
    if let Some(module) = music::drm::hosted() {
        logging::console();
        if let Err(error) = music::drm::host(&module) {
            log::error!("widevine: the cdm host failed: {error:#}");
            exit(1);
        }
        return ExitCode::SUCCESS;
    }
    // A command for the running Sonora is sent and answered here, without a log file, a
    // runtime or a window. Older macOS adds a `-psn_` argument to a Finder launch.
    let args = std::env::args_os()
        .filter(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .collect();
    let command = cli::parse(args, state::version());
    if !matches!(command, Ok(CommandType::Launch(_))) {
        console::attach();
    }
    let args = match command {
        Ok(CommandType::Launch(items)) => items,
        Ok(CommandType::Local(local)) => return cli::local(local),
        Ok(CommandType::Remote(request, format)) => {
            return match single::connect(request.streams()) {
                Ok(mut stream) => cli::run(&mut stream, &request, format),
                Err(_) => cli::not_running(),
            };
        }
        Err(refusal) => return refusal.exit(),
    };
    logging::init();

    let (sender, mut links) = tokio::sync::mpsc::unbounded_channel::<Vec<String>>();
    let (asked, mut commands) = tokio::sync::mpsc::unbounded_channel::<single::Asked>();
    let _socket = match single::claim(&args, sender.clone(), asked) {
        single::Instance::First(socket) => socket,
        single::Instance::Running => return ExitCode::SUCCESS,
        single::Instance::Failed => exit(1),
    };
    // Only the instance that owns the socket may replace Sonora, never a hand-off to one that runs.
    if state::start_staged(!args.is_empty()) {
        return ExitCode::SUCCESS;
    }
    // reqwest is built without a crypto provider, so a client built before this line panics.
    // Every client uses ring from here on. A second install only means another crate got there
    // first.
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();

    let io = match state::Io::new() {
        Ok(io) => io,
        Err(error) => {
            eprintln!("sonora: cannot start runtime: {error:#}");
            return ExitCode::FAILURE;
        }
    };

    let app = gpui_platform::application()
        .with_assets(assets::Assets)
        .with_http_client(Arc::new(http::Client::new(io.handle())));
    let opened_urls_sender = sender.clone();
    app.on_open_urls(move |opened| {
        opened_urls_sender.send(opened).ok();
    });
    app.on_reopen(show_window);

    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        dock::install_icon();
        if let Err(error) = assets::Assets.load_fonts(cx) {
            log::error!("sonora: cannot load bundled fonts: {error:#}");
        }

        let database = storage::Database::standard();
        let spotify = Arc::new(
            spotify::SpotifyProvider::from_env()
                .with_browser_confirmation(|| i18n::t!("login-browser-confirmed").to_string()),
        );
        let providers: Vec<Arc<dyn music::MusicProvider>> = vec![
            Arc::new(youtube::YouTubeProvider::new()),
            spotify.clone(),
            Arc::new(apple::AppleProvider::new()),
            Arc::new(tidal::TidalProvider::new()),
            Arc::new(deezer::DeezerProvider::new()),
            Arc::new(jellyfin::JellyfinProvider::new()),
            Arc::new(plex::PlexProvider::new()),
            Arc::new(subsonic::SubsonicProvider::new()),
            Arc::new(soundcloud::SoundCloudProvider::new()),
        ];
        let local_provider: Arc<dyn music::MusicProvider> = Arc::new(local::LocalProvider::new(
            dirs::cache_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("sonora"),
            database.clone(),
            storage::Cache::standard(),
        ));
        let lyrics_http = music::tls::client();
        let lyrics: Vec<Arc<dyn LyricsProvider>> = vec![
            Arc::new(local::LocalLyrics),
            Arc::new(subsonic::SubsonicLyrics::new()),
            Arc::new(jellyfin::JellyfinLyrics::new()),
            Arc::new(plex::PlexLyrics::new()),
            Arc::new(spotify.lyrics()),
            Arc::new(youtube::YouTubeLyrics::new()),
            Arc::new(lyric_sources::lrcred::LrcRed::new(lyrics_http.clone())),
            Arc::new(lyric_sources::unison::Unison::new(lyrics_http.clone())),
            Arc::new(lyric_sources::lrclib::LrcLib::new(lyrics_http.clone())),
            Arc::new(lyric_sources::kugou::Kugou::new(lyrics_http.clone())),
            Arc::new(lyric_sources::netease::NetEase::new(lyrics_http.clone())),
            Arc::new(lyric_sources::genius::Genius::new(lyrics_http)),
        ];
        let runtime = io.handle();
        state::init(cx, io, database, providers, local_provider, lyrics);
        // gpui gives quit handlers 200 ms, too short for a renewal, so this one blocks.
        cx.on_app_quit(move |_| {
            finish_renewals(&runtime);
            std::future::ready(())
        })
        .detach();
        #[cfg(target_os = "windows")]
        state::install_rounded_window_hook(set_corner_preference, cx);
        #[cfg(target_os = "macos")]
        state::install_rounded_window_hook(set_toolbar_style, cx);
        let startup = Sonora::global(cx).settings.read(cx).startup().to_owned();
        let start = Screen::from_id(&startup)
            .unwrap_or(Screen::Home)
            .destination();
        router::init(start, cx);
        let (look, overrides, language, pack, stillness, pace, remembered) = {
            let settings = Sonora::global(cx).settings.read(cx);
            (
                settings.look(),
                settings.theme_overrides(),
                settings.language().to_owned(),
                settings.icons().to_owned(),
                settings.stillness(),
                settings.pace(),
                settings.system_theme(),
            )
        };
        i18n::set(i18n::resolve(&language));
        icons::set(&pack);
        ui::motion::apply(stillness, pace, cx);
        ui::refresh_primary_paste(cx);
        // linux answers late
        let reported = match cfg!(any(target_os = "linux", target_os = "freebsd")) {
            true => None,
            false => Some(ThemeKind::reported(cx)),
        };
        ThemeKind::assume(reported.unwrap_or(remembered));
        if let Some(reported) = reported.filter(|reported| *reported != remembered) {
            Sonora::global(cx)
                .settings
                .clone()
                .update(cx, |settings, cx| settings.set_system_theme(reported, cx));
        }
        ui::Theme::init(look, &overrides, cx);
        ui::set_artwork_variants(thumbnail_at, cx);
        ui::set_artwork_originals(original_at, cx);

        let lingers = tray::install(show_window, toggle_window, cx);
        if lingers {
            cx.set_quit_mode(QuitMode::Explicit);
        }
        actions::register(lingers, cx);
        #[cfg(target_os = "macos")]
        gestures::install(cx);
        memory::watch(cx);

        open_window(cx).detach();
        let session = Sonora::global(cx).session.clone();
        session.update(cx, |session, cx| session.restore(cx));

        // A cold launch with files or links goes through the same batch a hot hand-off uses, now
        // that state exists to open them into. A link waits there for its provider to sign in.
        cx.subscribe(
            &Sonora::global(cx).links.clone(),
            |_, opened: &Opened, cx| match &opened.0 {
                // A station has no page, so its link plays it.
                Linked::Station(id) => {
                    let origin = Origin::station(ItemId::provider(id.as_str()));
                    let playback = Sonora::global(cx).playback.clone();
                    playback.update(cx, |playback, cx| playback.play_origin(origin, cx));
                }
                linked => {
                    if let Some(destination) = destination(linked) {
                        router::navigate(destination, cx);
                    }
                }
            },
        )
        .detach();
        if !args.is_empty() {
            sender.send(args.clone()).ok();
        }

        // Commands skip the open batching, since nothing arrives in bursts there.
        let control = Sonora::global(cx).control.clone();
        cx.spawn(async move |cx| {
            while let Some(asked) = commands.recv().await {
                control.update(cx, |control, cx| match asked {
                    single::Asked::Once(request, reply) => control.answer(request, reply, cx),
                    single::Asked::Watch(watch, sink) => control.watch(watch, sink, cx),
                });
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            let mut pending: Vec<String> = Vec::new();
            while let Some(items) = links.recv().await {
                // The first hand-off acts at once, the rest of the burst joins the queue.
                cx.update(|cx| follow(&items, false, cx));
                loop {
                    cx.background_executor().timer(OPEN_COALESCE).await;
                    let mut more = false;
                    while let Ok(items) = links.try_recv() {
                        pending.extend(items);
                        more = true;
                    }
                    if !more {
                        break;
                    }
                    let batch = std::mem::take(&mut pending);
                    cx.update(|cx| follow(&batch, true, cx));
                }
            }
        })
        .detach();

        cx.activate(true);
    });
    ExitCode::SUCCESS
}

/// Opens what a launch or a hand-off passed: a provider's link opens on that provider, and
/// anything else is read as a file to play. The first batch of an open starts playing at once,
/// later batches of the same open join its queue. An address no provider knows is refused with
/// a toast rather than tried as a file.
fn follow(items: &[String], tail: bool, cx: &mut App) {
    if !tail {
        show_window(cx);
    }
    let links = Sonora::global(cx).links.clone();
    let mut paths: Vec<PathBuf> = Vec::new();
    for item in items {
        if links.update(cx, |links, cx| links.open(item, cx)) {
            continue;
        }
        match cli::item::is_address(item) {
            true => Toasts::show(Outcome::Failed, "toast-link-unreadable", cx),
            false => paths.push(cli::item::local_path(item)),
        }
    }
    if !tail
        && !paths.is_empty()
        && Sonora::global(cx)
            .settings
            .read(cx)
            .now_playing_on_file_open()
    {
        router::navigate(Destination::Fullscreen, cx);
    }
    if !paths.is_empty() {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| playback.open_paths(paths, tail, cx));
    }
}

/// The smallest copy of `cover` its provider's image server holds that still covers `edge`
/// physical pixels, so a 48 pixel row never downloads the art a page header shows. `None` keeps
/// the url as it is.
fn thumbnail_at(cover: &str, edge: u32) -> Option<String> {
    THUMBNAILS
        .iter()
        .find_map(|thumbnail| thumbnail(cover, edge))
}

/// The unmodified art behind a Subsonic cover url. Some servers only keep a cover's animation
/// in the original, so the player asks for it when the sized copy is a still. Only the exact url
/// shape Sonora's Subsonic client hands out is rewritten; other services' urls and reshaped
/// urls are refused.
fn original_at(cover: &str) -> Option<String> {
    let (base, size) = cover.rsplit_once("&size=")?;
    let (signed, id) = base.rsplit_once("&id=")?;
    let (origin, _) = signed.split_once("/rest/getCoverArt?")?;
    let authority = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))?;
    if size.is_empty()
        || id.is_empty()
        || id.contains('&')
        || authority.is_empty()
        || authority.contains(['?', '#'])
    {
        return None;
    }
    Some(base.to_owned())
}

/// The page a link opens on, for the kinds of link that open a page.
fn destination(linked: &Linked) -> Option<Destination> {
    match linked {
        Linked::Track(id) => Some(Destination::Song(id.clone().into())),
        Linked::Album(id) => Some(Destination::Album(id.clone().into())),
        Linked::Artist(id) => Some(Destination::Artist(id.clone().into())),
        Linked::Playlist(id) => Some(Destination::Playlist(id.clone().into())),
        Linked::User(id) => Some(Destination::User(id.clone().into())),
        Linked::Station(_) | Linked::Jam(_) | Linked::Short => None,
    }
}

/// Blocks until Spotify's sign-in is safe on disk, for at most [`RENEWAL_WAIT`]. Exiting between
/// Spotify sending a new refresh token and Sonora saving it signs the account out.
fn finish_renewals(runtime: &tokio::runtime::Handle) {
    let finished = runtime
        .block_on(async { tokio::time::timeout(RENEWAL_WAIT, spotify::finish_renewals()).await });
    if finished.is_err() {
        log::warn!("sonora: quitting before spotify answered the sign-in renewal");
    }
}

fn show_window(cx: &mut App) {
    match cx
        .windows()
        .into_iter()
        .find(|window| window.downcast::<Root>().is_some())
    {
        Some(window) => {
            window
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
        None => {
            dock::show(true);
            let opening = open_window(cx);
            // Closing the mini player first would leave no window, which quits Sonora.
            cx.spawn(async move |cx| {
                opening.await;
                cx.update(close_mini_player);
            })
            .detach();
            cx.activate(true);
            return;
        }
    }
    // The mini player may still be handling the expand click, so close it after its update.
    cx.defer(close_mini_player);
    cx.activate(true);
}

fn close_mini_player(cx: &mut App) {
    for window in cx
        .windows()
        .into_iter()
        .filter(|window| window.downcast::<MiniPlayer>().is_some())
    {
        window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// What a tray click does to the main window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowAction {
    Show,
    Hide,
}

/// Shows the window when it is hidden, minimized or closed, and hides it when it is visible.
fn toggle_window(cx: &mut App) {
    // The mini player is not the main window, so a tray click alone still brings Root back.
    let visible = main_window(cx)
        .and_then(|window| window.update(cx, |_, window, _| window.is_visible()).ok());
    match window_action(visible) {
        WindowAction::Show => reveal_window(visible, cx),
        WindowAction::Hide => hide_window(cx),
    }
}

/// Brings the window back from the tray. Linux reopens a window that is there but hidden, since a
/// Wayland compositor raises a window only for an activation token the tray never hands over.
fn reveal_window(visible: Option<bool>, cx: &mut App) {
    if cfg!(target_os = "linux") && visible == Some(false) {
        hide_window(cx);
    }
    show_window(cx);
}

/// Linux closes the window into the tray, since a Wayland compositor may not minimize at all.
#[cfg(target_os = "linux")]
fn hide_window(cx: &mut App) {
    actions::hide_to_tray(cx);
}

#[cfg(not(target_os = "linux"))]
fn hide_window(cx: &mut App) {
    if let Some(window) = main_window(cx) {
        window
            .update(cx, |_, window, _| window.minimize_window())
            .ok();
    }
}

fn main_window(cx: &App) -> Option<gpui::AnyWindowHandle> {
    cx.windows()
        .into_iter()
        .find(|window| window.downcast::<Root>().is_some())
}

/// Picks the action from whether the window is visible, `None` when there is no window.
fn window_action(visible: Option<bool>) -> WindowAction {
    match visible {
        Some(true) => WindowAction::Hide,
        Some(false) | None => WindowAction::Show,
    }
}

/// Drops the main view after the mini player opens. Shared playback and navigation stay alive,
/// using the same window lifecycle as closing to the tray.
fn dismiss_main_window(cx: &mut App) {
    for window in cx
        .windows()
        .into_iter()
        .filter(|window| window.downcast::<Root>().is_some())
    {
        window
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

/// Shows the mini player, creating it without another remote-control bridge or changing the
/// main window's saved placement.
fn open_mini_player(cx: &mut App) {
    if let Some(window) = cx
        .windows()
        .into_iter()
        .find(|window| window.downcast::<MiniPlayer>().is_some())
    {
        window
            .update(cx, |_, window, _| window.activate_window())
            .ok();
        cx.defer(dismiss_main_window);
        return;
    }
    let display = cx
        .active_window()
        .and_then(|handle| {
            handle
                .update(cx, |_, window, cx| window.display(cx))
                .ok()
                .flatten()
        })
        .or_else(|| cx.primary_display());
    let theme = *cx.theme();
    let size = size(theme.metrics.cover * 2.2, theme.metrics.cover * 2.3);
    let bounds = display.as_ref().map_or_else(
        || Bounds::centered(None, size, cx),
        |display| {
            let area = display.visible_bounds();
            let size = gpui::size(
                size.width.min(area.size.width),
                size.height.min(area.size.height),
            );
            let right = (area.right() - size.width - theme.metrics.pad).max(area.origin.x);
            let top = (area.origin.y + theme.metrics.pad).min(area.bottom() - size.height);
            Bounds::new(point(right, top), size)
        },
    );
    let least = gpui::size(theme.metrics.cover * 2., theme.metrics.cover * 2.);
    let (placement, display_id) = state::mini_player_placement(least, cx)
        .map(|(placement, display)| (placement, Some(display)))
        .unwrap_or_else(|| {
            (
                WindowBounds::Windowed(bounds),
                display.map(|display| display.id()),
            )
        });
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(placement),
            display_id,
            window_background: ui::backdrop(theme.blur_window, theme.transparent),
            kind: WindowKind::Floating,
            titlebar: Some(TitlebarOptions {
                title: Some(i18n::t!("mini-player-title")),
                appears_transparent: true,
                // The mini player's header supplies its own close button.
                traffic_light_position: Some(point(-theme.metrics.cover * 2., Pixels::ZERO)),
            }),
            is_movable: true,
            is_resizable: true,
            is_minimizable: false,
            app_owns_titlebar_drag: true,
            window_min_size: Some(least),
            inactive_frame_interval: Sonora::global(cx).settings.read(cx).battery_saver(),
            app_id: Some(assets::app_id().into()),
            ..Default::default()
        },
        |window, cx| {
            #[cfg(target_os = "windows")]
            {
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
                };
                set_corner_preference(
                    window,
                    Sonora::global(cx).settings.read(cx).window_rounding(),
                );
                if let Some(handle) = platform_handle(window) {
                    // GPUI's floating kind does not set the Windows topmost style.
                    let pinned = unsafe {
                        SetWindowPos(
                            handle,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        )
                    };
                    if pinned == 0 {
                        log::warn!(
                            "window: cannot keep mini player on top: {}",
                            std::io::Error::last_os_error()
                        );
                    }
                }
            }
            #[cfg(target_os = "macos")]
            keep_over_other_apps(window);
            state::attach_remote(platform_handle(window), cx);
            state::remember_mini_player(window, cx);
            cx.new(|cx| MiniPlayer::new(window, cx))
        },
    );
    cx.spawn(async move |cx| match result.await {
        // The main window is still handling the button click and cannot be updated yet.
        Ok(_) => cx.update(|cx| cx.defer(dismiss_main_window)),
        Err(error) => log::error!("window: cannot open mini player: {error:#}"),
    })
    .detach();
}

/// Opens the main window, resolving once it exists.
fn open_window(cx: &mut App) -> gpui::Task<()> {
    let Sonora {
        session,
        library,
        playback,
        queue,
        ..
    } = Sonora::global(cx);
    let (session, library, playback, queue) = (
        session.clone(),
        library.clone(),
        playback.clone(),
        queue.clone(),
    );
    let (placement, display_id) = state::window_placement(LEAST_SIZE, cx)
        .map(|(placement, display_id)| (placement, Some(display_id)))
        .unwrap_or_else(|| {
            (
                WindowBounds::Windowed(Bounds::centered(None, FIRST_SIZE, cx)),
                None,
            )
        });

    let settings = Sonora::global(cx).settings.read(cx);
    let battery_saver = settings.battery_saver();
    let frame_cap = settings.frame_cap();
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let decorations = settings.window_decorations();
    #[cfg(target_os = "macos")]
    let traffic_lights = {
        // AppKit places the buttons in screen points before the window takes its zoom.
        let zoom = settings.interface_scale();
        views::traffic_lights(settings, cx.theme().metrics.title_bar, zoom).map(|side| side * zoom)
    };
    #[cfg(not(target_os = "macos"))]
    let traffic_lights = gpui::point(px(9.), px(9.));
    let look = settings.look();
    // A background image covers the window, so it opens opaque to the desktop.
    let backed = settings.background_image().is_some();
    let background = ui::backdrop(look.blur_window, look.transparent && !backed);

    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(placement),
            display_id,
            window_background: background,
            titlebar: Some(TitlebarOptions {
                title: Some("Sonora".into()),
                appears_transparent: true,
                traffic_light_position: Some(traffic_lights),
            }),
            frame_interval: frame_cap,
            inactive_frame_interval: battery_saver,
            // Low Power Mode and power-saver profiles would otherwise cap every frame at 30 fps.
            low_power_frame_interval: None,
            is_movable: true,
            is_resizable: true,
            app_owns_titlebar_drag: true,
            app_id: Some(assets::app_id().into()),
            window_min_size: Some(LEAST_SIZE),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            window_decorations: Some(decorations),
            ..Default::default()
        },
        |window, cx| {
            #[cfg(target_os = "linux")]
            x11_icon::install(window);
            window.set_rem_size(cx.theme().font_size);
            window.set_zoom(Sonora::global(cx).settings.read(cx).interface_scale(), cx);
            #[cfg(target_os = "windows")]
            set_corner_preference(
                window,
                Sonora::global(cx).settings.read(cx).window_rounding(),
            );
            let handle = platform_handle(window);
            state::attach_remote(handle, cx);
            #[cfg(windows)]
            if let Some(handle) = handle {
                app_icon::install(handle);
                thumbbar::install(window.window_handle().window_id(), handle, cx);
            }
            #[cfg(windows)]
            window_title::install(window.window_handle(), cx);
            state::remember_window(window, cx);
            cx.new(|cx| Root::new(session, library, playback, queue, window, cx))
        },
    );
    // gpui opens the window on the app's next turn, and Sonora cannot run without it.
    cx.spawn(async move |_| {
        opening.await.expect("failed to open window");
    })
}

// DWM only offers two rounded presets (no arbitrary radius), so the four `Rounding` choices
// collapse onto them: `Square` turns rounding off, `Subtle` gets the small radius, and
// `Rounded`/`Round` both get the normal one, since DWM has nothing rounder than that.
#[cfg(target_os = "windows")]
fn set_corner_preference(window: &gpui::Window, rounding: ui::Rounding) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWM_WINDOW_CORNER_PREFERENCE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DWMWCP_ROUND, DWMWCP_ROUNDSMALL, DwmSetWindowAttribute,
    };

    let Ok(RawWindowHandle::Win32(handle)) =
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    else {
        return;
    };
    let handle = handle.hwnd.get() as *mut std::ffi::c_void;
    let preference: DWM_WINDOW_CORNER_PREFERENCE = match rounding {
        ui::Rounding::Square => DWMWCP_DONOTROUND,
        ui::Rounding::Subtle => DWMWCP_ROUNDSMALL,
        ui::Rounding::Rounded | ui::Rounding::Round => DWMWCP_ROUND,
    };
    unsafe {
        DwmSetWindowAttribute(
            handle,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &preference as *const _ as *const std::ffi::c_void,
            size_of_val(&preference) as u32,
        );
    }
}

/// Sizes the window's corners through the toolbar style, the one control AppKit offers over them:
/// a window without a toolbar gets the smallest radius, a compact toolbar a larger one and a
/// unified toolbar the largest. The toolbar stays empty, so only the frame changes. Before
/// macOS 26 every style shares one radius.
#[cfg(target_os = "macos")]
fn set_toolbar_style(window: &gpui::Window, rounding: ui::Rounding) {
    use objc2::{MainThreadMarker, MainThreadOnly as _};
    use objc2_app_kit::{NSToolbar, NSView, NSWindowToolbarStyle};
    use objc2_foundation::NSString;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Some(mtm) = MainThreadMarker::new() else {
        return log::warn!("window: toolbar style changed off the main thread");
    };
    let Ok(RawWindowHandle::AppKit(handle)) =
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    else {
        return;
    };
    // SAFETY: GPUI hands out its live `NSView` for the window, and this runs on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let Some(native) = view.window() else {
        return;
    };

    let style = match rounding {
        ui::Rounding::Square | ui::Rounding::Subtle => None,
        ui::Rounding::Rounded => Some(NSWindowToolbarStyle::UnifiedCompact),
        ui::Rounding::Round => Some(NSWindowToolbarStyle::Unified),
    };
    match style {
        None => native.setToolbar(None),
        Some(style) => {
            if native.toolbar().is_none() {
                let toolbar = NSToolbar::initWithIdentifier(
                    NSToolbar::alloc(mtm),
                    &NSString::from_str("sonora.corners"),
                );
                native.setToolbar(Some(&toolbar));
            }
            native.setToolbarStyle(style);
        }
    }
}

/// Keeps a floating window in sight while another app is active. GPUI makes it an `NSPanel`,
/// which AppKit hides on deactivation and leaves on one Space, so a pinned mini player would
/// vanish on the first click into another app.
#[cfg(target_os = "macos")]
fn keep_over_other_apps(window: &gpui::Window) {
    use objc2_app_kit::{NSView, NSWindowCollectionBehavior};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(RawWindowHandle::AppKit(handle)) =
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    else {
        return;
    };
    // SAFETY: GPUI hands out its live `NSView` for the window, and window creation runs on the
    // main thread.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let Some(native) = view.window() else {
        return;
    };
    native.setHidesOnDeactivate(false);
    native.setCollectionBehavior(
        native.collectionBehavior()
            | NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
}

#[cfg(target_os = "windows")]
fn platform_handle(window: &gpui::Window) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let handle = handle.hwnd.get() as *mut std::ffi::c_void;
    hide_system_caption(handle);
    clamp_maximize(handle);
    Some(handle)
}

// DWM draws the caption buttons behind the client area, where an opaque window hides them
// and a transparent or blurred one shows them beside Sonora's own. They come with
// `WS_SYSMENU`, so that is the style to drop: `WS_CAPTION` has to stay, because DWM only
// animates minimize, restore and close on a window that carries it. Alt+F4 and the taskbar
// still close the window; only the Alt+Space menu goes, and Sonora's title bar has no use
// for it.
#[cfg(target_os = "windows")]
fn hide_system_caption(handle: *mut std::ffi::c_void) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WS_SYSMENU,
    };

    unsafe {
        let style = GetWindowLongPtrW(handle, GWL_STYLE);
        if style & WS_SYSMENU as isize == 0 {
            return;
        }
        SetWindowLongPtrW(handle, GWL_STYLE, style & !(WS_SYSMENU as isize));
        SetWindowPos(
            handle,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[cfg(target_os = "windows")]
const MAXIMIZE_SUBCLASS: usize = 1;

/// Keeps a maximized window off the taskbar, which Windows covers once `hide_system_caption`
/// drops `WS_SYSMENU`. The clamp works on the final rectangle and not in `WM_GETMINMAXINFO`,
/// because Windows only carries that size over to a larger monitor when it is at least the
/// size of the primary one.
#[cfg(target_os = "windows")]
fn clamp_maximize(handle: *mut std::ffi::c_void) {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;

    unsafe { SetWindowSubclass(handle, Some(work_area), MAXIMIZE_SUBCLASS, 0) };
}

/// Pulls each edge of a maximized window that covers its whole monitor back to that monitor's
/// work area, keeping the frame overhang Windows adds past the other edges. Fullscreen strips
/// `WS_CAPTION` but keeps `WS_MAXIMIZE`, so a window without a caption is left alone.
#[cfg(target_os = "windows")]
unsafe extern "system" fn work_area(
    handle: *mut std::ffi::c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    _subclass: usize,
    _data: usize,
) -> isize {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };
    use windows_sys::Win32::UI::Shell::DefSubclassProc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongPtrW, IsZoomed, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS,
        WM_WINDOWPOSCHANGING, WS_CAPTION,
    };

    unsafe {
        if message == WM_WINDOWPOSCHANGING
            && IsZoomed(handle) != 0
            && GetWindowLongPtrW(handle, GWL_STYLE) & WS_CAPTION as isize == WS_CAPTION as isize
        {
            let position = &mut *(lparam as *mut WINDOWPOS);
            let rect = RECT {
                left: position.x,
                top: position.y,
                right: position.x + position.cx,
                bottom: position.y + position.cy,
            };
            let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
            let mut monitor_info: MONITORINFO = std::mem::zeroed();
            monitor_info.cbSize = size_of::<MONITORINFO>() as u32;
            if position.flags & (SWP_NOMOVE | SWP_NOSIZE) == 0
                && GetMonitorInfoW(monitor, &mut monitor_info) != 0
            {
                let (screen, work) = (monitor_info.rcMonitor, monitor_info.rcWork);
                let covers = rect.left <= screen.left
                    && rect.top <= screen.top
                    && rect.right >= screen.right
                    && rect.bottom >= screen.bottom;
                if covers {
                    position.x += work.left - screen.left;
                    position.y += work.top - screen.top;
                    position.cx -= (screen.right - screen.left) - (work.right - work.left);
                    position.cy -= (screen.bottom - screen.top) - (work.bottom - work.top);
                }
            }
        }
        DefSubclassProc(handle, message, wparam, lparam)
    }
}

#[cfg(not(target_os = "windows"))]
fn platform_handle(_window: &gpui::Window) -> Option<*mut std::ffi::c_void> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visible_window_is_hidden() {
        assert_eq!(window_action(Some(true)), WindowAction::Hide);
    }

    #[test]
    fn a_minimized_or_closed_window_is_shown() {
        assert_eq!(window_action(Some(false)), WindowAction::Show);
        assert_eq!(window_action(None), WindowAction::Show);
    }

    const SUBSONIC_COVERS: &str = "https://navidrome.example/rest/getCoverArt?u=de%40ep.me&t=token&s=salt&v=1.16.1&c=sonora&f=json";

    #[test]
    fn original_at_drops_the_size_of_a_subsonic_cover() {
        let sized = format!("{SUBSONIC_COVERS}&id=al-1&size=300");
        assert_eq!(
            original_at(&sized).as_deref(),
            Some(format!("{SUBSONIC_COVERS}&id=al-1").as_str())
        );
    }

    #[test]
    fn original_at_refuses_other_services_and_reshaped_cover_urls() {
        let other_service =
            "https://jellyfin.example/Items/abc/Images/Primary?tag=1&id=al-1&size=300";
        assert_eq!(original_at(other_service), None);
        assert_eq!(
            original_at("file:///rest/getCoverArt?u=de%40ep.me&id=al-1&size=300"),
            None
        );
        assert_eq!(original_at(&format!("{SUBSONIC_COVERS}&id=al-1")), None);
        assert_eq!(
            original_at(&format!("{SUBSONIC_COVERS}&id=&size=300")),
            None
        );
        assert_eq!(
            original_at(&format!("{SUBSONIC_COVERS}&id=al-1&x=1&size=300")),
            None
        );
    }
}
