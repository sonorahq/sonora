use anyhow::{Context as _, Result};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle, RawWindowHandle};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::xcb_ffi::XCBConnection;

/// The largest icon put on X11 windows, the largest size KWin reads from `_NET_WM_ICON`. The 256
/// and 512 px icons would make the property 14 times larger, all decoded on the main thread and
/// sent to the X server whenever a window opens.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_up_to_the_largest_is_published_whole() {
        let pixels = pixels().unwrap();
        let mut rest = pixels.as_slice();
        let mut sizes = Vec::new();
        while let [width, height, body @ ..] = rest {
            assert_eq!(width, height);
            sizes.push(*width);
            rest = &body[(width * height) as usize..];
        }
        assert!(rest.is_empty());

        let expected: Vec<u32> = crate::assets::LINUX_ICONS
            .iter()
            .map(|(size, _)| *size)
            .filter(|size| *size <= LARGEST)
            .collect();
        assert_eq!(sizes, expected);
        assert_eq!(sizes.last(), Some(&LARGEST));
    }

    #[test]
    fn pixels_are_argb() {
        let pixels = pixels().unwrap();
        let png = crate::assets::LINUX_ICONS[0].1;
        let image = image::load_from_memory(png).unwrap().into_rgba8();
        let [r, g, b, a] = image.get_pixel(8, 8).0;

        assert_eq!(pixels[2 + 8 * 16 + 8], u32::from_be_bytes([a, r, g, b]));
    }
}
