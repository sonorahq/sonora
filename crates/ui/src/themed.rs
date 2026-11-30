use std::collections::HashMap;
use std::mem;
use std::sync::{Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Window, WindowId,
};

use crate::Theme;
use crate::theme::ActiveTheme as _;

static WINDOW_THEMES: OnceLock<Mutex<HashMap<WindowId, Theme>>> = OnceLock::new();

/// Registers or clears an explicit theme override for a secondary window (`window_id`), ensuring
/// tooltips and deferred overlays inside that window match its visual theme.
pub fn set_window_theme(window: WindowId, theme: Option<Theme>) {
    let map = WINDOW_THEMES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match theme {
        Some(theme) => {
            guard.insert(window, theme);
        }
        None => {
            guard.remove(&window);
        }
    }
}

/// Clears any explicit theme override registered for `window`.
pub fn clear_window_theme(window: WindowId) {
    set_window_theme(window, None);
}

/// Returns the active theme for `window`, honoring per-window overrides before falling back to the
/// contextual theme (`*cx.theme()`).
pub fn window_theme(window: &Window, cx: &App) -> Theme {
    let id = window.window_handle().window_id();
    WINDOW_THEMES
        .get()
        .and_then(|map| {
            map.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&id)
                .copied()
        })
        .unwrap_or_else(|| *cx.theme())
}

/// Draws its child in another theme than the window's, for a subtree that keeps its own colours
/// while the rest of the window already wears different ones. Whatever reads `cx.theme()` while
/// the child lays out, prepaints and paints sees `theme`. Deferred elements and tooltips draw
/// after the wrapper lets go, so they see the window's theme.
pub struct Themed {
    theme: Theme,
    child: AnyElement,
}

impl Themed {
    pub fn new(theme: Theme, child: impl IntoElement) -> Self {
        Self {
            theme,
            child: child.into_any_element(),
        }
    }
}

impl Element for Themed {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = &mut self.child;
        let layout = wearing(&self.theme, cx, |cx| child.request_layout(window, cx));
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        wearing(&self.theme, cx, |cx| child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        wearing(&self.theme, cx, |cx| child.paint(window, cx));
    }
}

/// Runs `f` with `theme` as the global theme and puts the window's own back afterwards.
fn wearing<R>(theme: &Theme, cx: &mut App, f: impl FnOnce(&mut App) -> R) -> R {
    let worn = mem::replace(cx.global_mut::<Theme>(), *theme);
    let result = f(cx);
    *cx.global_mut::<Theme>() = worn;
    result
}
