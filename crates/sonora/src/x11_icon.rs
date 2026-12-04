use anyhow::{Context as _, Result};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::xcb_ffi::XCBConnection;

/// The largest icon KWin reads from `_NET_WM_ICON`. Each X11 window decodes and sends icons
/// on the main thread, which makes the 256 and 512 px sizes costly.
const LARGEST: u32 = 128;

/// Publishes the icon sizes window managers read on X11 windows. Wayland resolves the icon
/// through the app id.
pub fn install(window: &gpui::Window) {
    if let Err(error) = set_icons(window) {
        log::warn!("icon: cannot set the X11 window icons: {error:#}");
    }
}

/// Borrows GPUI's connection for one property update and leaves ownership and events with GPUI.
fn set_icons(window: &gpui::Window) -> Result<()> {
    let RawWindowHandle::Xcb(handle) =
        raw_window_handle::HasWindowHandle::window_handle(window)?.as_raw()
    else {
        return Ok(());
    };
    let RawDisplayHandle::Xcb(display) = window.display_handle()?.as_raw() else {
        return Ok(());
    };
    let connection = display
        .connection
        .context("cannot find the X11 connection")?;
    let connection = unsafe { XCBConnection::from_raw_xcb_connection(connection.as_ptr(), false) }
        .context("cannot borrow the X11 connection")?;
    let atom = connection
        .intern_atom(false, b"_NET_WM_ICON")?
        .reply()?
        .atom;
    let pixels = pixels()?;
    connection
        .change_property32(
            PropMode::REPLACE,
            handle.window.get(),
            atom,
            AtomEnum::CARDINAL,
            &pixels,
        )?
        .check()?;
    connection.flush().context("cannot flush the window icons")
}

/// The `_NET_WM_ICON` data: every icon up to `LARGEST`, each as its width, its height and its
/// ARGB pixels row by row.
fn pixels() -> Result<Vec<u32>> {
    let icons = || {
        crate::assets::LINUX_ICONS
            .iter()
            .filter(|(size, _)| *size <= LARGEST)
    };
    let words = icons().map(|(size, _)| 2 + (size * size) as usize).sum();
    let mut pixels = Vec::with_capacity(words);
    for &(_, png) in icons() {
        let image = image::load_from_memory(png)
            .context("cannot decode the window icon")?
            .into_rgba8();
        let (width, height) = image.dimensions();
        pixels.extend([width, height]);
        pixels.extend(image.pixels().map(|pixel| {
            let [r, g, b, a] = pixel.0;
            u32::from_be_bytes([a, r, g, b])
        }));
    }
    Ok(pixels)
}
