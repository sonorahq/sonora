use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, Entity, Hsla, Pixels, Point, Render, Size, Window, div, point, px,
};
use state::{DynamicIslandAnchor, Sonora};
use ui::ActiveTheme as _;

use super::dynamic_island::DynamicIsland;
use crate::root::ui_font;

/// The desktop window that carries the Dynamic Island above other windows.
pub struct IslandWindow {
    island: Entity<DynamicIsland>,
}

/// The popup owns its native clip for exactly as long as it owns the island.
pub(super) struct Desktop {
    #[cfg(windows)]
    clip: Clip,
}

#[cfg(windows)]
type Clip = Box<dyn FnMut(&Window, Size<Pixels>, Pixels) -> Size<Pixels>>;

impl IslandWindow {
    /// Open at the first frame's actual size and anchor, including the listener's interface scale.
    pub fn initial_bounds(area: Bounds<Pixels>, cx: &App) -> Bounds<Pixels> {
        bounds(frame_size(DynamicIsland::initial_size(cx), cx), area, cx)
    }

    pub fn new(
        cx: &mut Context<Self>,
        #[cfg(windows)] clip: impl FnMut(&Window, Size<Pixels>, Pixels) -> Size<Pixels> + 'static,
    ) -> Self {
        let desktop = Desktop {
            #[cfg(windows)]
            clip: Box::new(clip),
        };
        let island = cx.new(|cx| DynamicIsland::desktop(desktop, cx));
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        Self { island }
    }
}

impl Render for IslandWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Sonora::global(cx).settings.read(cx);
        let font = ui_font(settings.font(), i18n::language() == i18n::Language::Persian);
        window.set_rem_size(cx.theme().font_size);
        window.set_zoom(settings.interface_scale(), cx);
        div()
            .relative()
            .size_full()
            // Antialias the painted outline against the fill, not the opaque swap chain's black.
            .when(cfg!(windows), |this| {
                this.bg(Hsla {
                    a: 1.,
                    ..cx.theme().popover
                })
            })
            .font(font)
            .child(self.island.clone())
    }
}

impl Desktop {
    /// Fit the native frame to the same spring sample that paints the island.
    pub(super) fn fit(
        &mut self,
        slot: Size<Pixels>,
        _radius: Pixels,
        dragging: bool,
        window: &mut Window,
        cx: &App,
    ) -> Point<Pixels> {
        #[cfg(windows)]
        let size = (self.clip)(window, slot, _radius);
        #[cfg(not(windows))]
        let size = frame_size(slot, cx);
        let current = window.bounds();
        let area = window
            .display(cx)
            .map_or(current, |display| display.visible_bounds());
        let mut next = bounds(size, area, cx);
        if dragging {
            next.origin = current.origin;
        }
        #[cfg(windows)]
        let changed = {
            let dpi = window.scale_factor() / window.zoom();
            current.to_device_pixels(dpi) != next.to_device_pixels(dpi)
        };
        #[cfg(not(windows))]
        let changed = current != next;
        if changed {
            window.set_bounds(next, None);
        }
        let inset = shadow_inset(cx);
        point(inset, inset)
    }
}

fn shadow_inset(cx: &App) -> Pixels {
    match cfg!(windows) {
        true => Pixels::ZERO,
        false => cx.theme().metrics.pad * 1.5,
    }
}

fn frame_size(slot: Size<Pixels>, cx: &App) -> Size<Pixels> {
    let zoom = Sonora::global(cx).settings.read(cx).interface_scale();
    slot.map(|side| ((side + shadow_inset(cx) * 2.) * zoom).ceil())
}

fn bounds(size: Size<Pixels>, area: Bounds<Pixels>, cx: &App) -> Bounds<Pixels> {
    let settings = Sonora::global(cx).settings.read(cx);
    let margin = cx.theme().metrics.pad * 1.5;
    let left = area.origin.x;
    let top = area.origin.y;
    let right = (area.right() - size.width).max(left);
    let bottom = (area.bottom() - size.height).max(top);
    let center = left + (area.size.width - size.width) / 2.;
    let origin = match (
        settings.dynamic_island_anchor(),
        settings.dynamic_island_spot(),
    ) {
        (DynamicIslandAnchor::Free, Some((x, y))) => point(px(x), px(y)),
        (DynamicIslandAnchor::TopLeft, _) => point(left + margin, top + margin),
        (DynamicIslandAnchor::TopRight, _) => point(right - margin, top + margin),
        (DynamicIslandAnchor::Bottom, _) => point(center, bottom - margin),
        _ => point(center, top + margin),
    };
    Bounds {
        origin: point(
            origin.x.round().clamp(left, right),
            origin.y.round().clamp(top, bottom),
        ),
        size,
    }
}
