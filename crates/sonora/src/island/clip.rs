//! GPUI's Windows popup is an overlapped window with a hidden caption. Its client origin
//! isn't necessarily the window origin, and `set_bounds` posts the resize to the UI thread.

use gpui::{Pixels, Size, Window, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMSBT_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRoundRectRgn, DeleteObject, HRGN, SetWindowRgn,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};

/// Only remember geometry, never a borrowed HWND or an HRGN handed off to Windows.
#[derive(Clone, Copy, PartialEq)]
struct Region {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    diameter: i32,
}

/// Clip the current client and return the GPUI frame needed for the next placement.
pub(super) fn new(
    window: &Window,
) -> impl FnMut(&Window, Size<Pixels>, Pixels) -> Size<Pixels> + use<> {
    if let Some(hwnd) = handle(window) {
        // GPUI already hides the popup's border. Suppress the non-client shadow and system
        // backdrop too. Older Windows versions simply ignore unsupported attributes.
        for (attribute, value) in [
            (DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED),
            (DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE),
        ] {
            // SAFETY: The window is live on this thread and DWM copies the value synchronously.
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    attribute as u32,
                    (&raw const value).cast(),
                    size_of_val(&value) as u32,
                );
            }
        }
    }

    let mut last = None;
    move |window, slot, radius| {
        let Some(hwnd) = handle(window) else {
            return slot.map(|side| side * window.zoom());
        };
        // GPUI's paint scale includes interface zoom; native frame bounds do not.
        let scale = window.scale_factor();
        let dpi = scale / window.zoom();
        let pixels = slot.to_device_pixels(scale);
        let (width, height) = (pixels.width.0, pixels.height.0);
        let diameter = (radius.as_f32() * 2. * scale).round() as i32;
        if let Some(region) = Region::measure(hwnd, width, height, diameter)
            && last != Some(region)
            && region.apply(hwnd)
        {
            last = Some(region);
        }

        // GPUI places the visible frame, including the left, right and bottom borders.
        // Match its fallback on Windows 10, which lacks the thickness attribute.
        let border = frame_border(hwnd);
        size(
            px((width + 2 * border) as f32 / dpi),
            px((height + border) as f32 / dpi),
        )
    }
}

impl Region {
    /// During growth don't expose the old client's square corners; during contraction
    /// don't expose the cleared area beyond the new paint. WM_SIZE triggers a new render.
    fn measure(hwnd: HWND, width: i32, height: i32, diameter: i32) -> Option<Self> {
        let mut outer = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: All three calls write to local buffers for GPUI's live window.
        unsafe {
            if GetWindowRect(hwnd, &mut outer) == 0
                || GetClientRect(hwnd, &mut client) == 0
                || ClientToScreen(hwnd, &mut origin) == 0
            {
                return None;
            }
        }
        let width = width.min(client.right);
        let height = height.min(client.bottom);
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(Self {
            x: origin.x - outer.left,
            y: origin.y - outer.top,
            width,
            height,
            diameter: diameter.clamp(1, width.min(height)),
        })
    }

    /// GDI omits the final row and column of a rounded region. The caller owns the handle.
    fn create(self) -> HRGN {
        // SAFETY: GDI takes only the coordinates and dimensions by value.
        unsafe {
            CreateRoundRectRgn(
                self.x,
                self.y,
                self.x + self.width + 1,
                self.y + self.height + 1,
                self.diameter,
                self.diameter,
            )
        }
    }

    fn apply(self, hwnd: HWND) -> bool {
        let region = self.create();
        if region.is_null() {
            log::warn!("island: cannot create window region");
            return false;
        }
        // SAFETY: On success Windows owns the region until replacement or destruction;
        // only free a failed one. The HWND is borrowed from the current GPUI window.
        unsafe {
            if SetWindowRgn(hwnd, region, 1) == 0 {
                DeleteObject(region);
                log::warn!("island: cannot apply window region");
                return false;
            }
        }
        true
    }
}

fn handle(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(handle.hwnd.get() as HWND)
}

fn frame_border(hwnd: HWND) -> i32 {
    let mut thickness = 0u32;
    // SAFETY: The attribute writes one UINT into the local buffer.
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_VISIBLE_FRAME_BORDER_THICKNESS as u32,
            (&raw mut thickness).cast(),
            size_of_val(&thickness) as u32,
        )
    };
    if result < 0 { 1 } else { thickness as i32 }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Graphics::Gdi::{COMPLEXREGION, GetRgnBox, PtInRegion};

    use super::*;

    #[test]
    fn native_clip_keeps_the_last_pixel_but_not_the_corners() {
        for (height, diameter) in [(48, 48), (91, 50), (136, 52)] {
            let shape = Region {
                x: 4,
                y: 0,
                width: 305,
                height,
                diameter,
            };
            let region = shape.create();
            assert!(!region.is_null());
            let mut bounds = RECT::default();
            // SAFETY: This test owns the region and never passes it to a window.
            unsafe {
                let kind = GetRgnBox(region, &mut bounds);
                let corner = PtInRegion(region, shape.x, shape.y);
                DeleteObject(region);
                assert_eq!(kind, COMPLEXREGION);
                assert_eq!(corner, 0);
            }
            assert_eq!((bounds.left, bounds.top), (shape.x, shape.y));
            assert_eq!(
                (bounds.right, bounds.bottom),
                (shape.x + shape.width, height)
            );
        }
    }
}
