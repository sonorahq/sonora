//! What lies behind a see-through window: the desktop as it is, the platform's blur, or on Windows
//! a sheet of glass that bends and frosts the desktop. The glass is HyperGlass, the engine of the
//! RustyFiles file manager, which draws on a composition layer under the one gpui draws on.

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use gpui::Task;
use gpui::{Context, Window, WindowBackgroundAppearance};

use crate::theme::{ActiveTheme as _, backdrop};

/// Whether this platform can lay glass behind a window.
pub const WINDOW_GLASS: bool = cfg!(windows);
/// The highest value a dial of the glass takes. The lowest is 0.
pub const MAX_GLASS: f32 = 100.;

/// How soon the first look at a glass that is starting comes. Each look after it waits twice as
/// long, up to `HELD`.
#[cfg(windows)]
const STARTING: Duration = Duration::from_millis(50);
/// How often a glass on show is looked at, so a window that lost it turns to the blur.
#[cfg(windows)]
const HELD: Duration = Duration::from_millis(500);

/// How the glass behind a window looks, each value from 0 to `MAX_GLASS`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassLook {
    pub frost: f32,
    pub tint: f32,
    pub refraction: f32,
    pub saturation: f32,
}

impl Default for GlassLook {
    fn default() -> Self {
        Self {
            frost: 52.,
            tint: 50.,
            refraction: 67.,
            saturation: 62.,
        }
    }
}

/// One value of the glass the listener can turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassDial {
    /// How hard the desktop is blurred.
    Frost,
    /// How much of the theme's tone lies over the desktop.
    Tint,
    /// How far the edges bend the desktop.
    Refraction,
    /// How strong the desktop's colours are.
    Saturation,
}

impl GlassDial {
    pub const ALL: [Self; 4] = [Self::Frost, Self::Tint, Self::Refraction, Self::Saturation];

    pub fn id(self) -> &'static str {
        match self {
            Self::Frost => "glass-frost",
            Self::Tint => "glass-tint",
            Self::Refraction => "glass-refraction",
            Self::Saturation => "glass-saturation",
        }
    }

    pub fn read(self, look: GlassLook) -> f32 {
        match self {
            Self::Frost => look.frost,
            Self::Tint => look.tint,
            Self::Refraction => look.refraction,
            Self::Saturation => look.saturation,
        }
    }
}

/// The background one window asks the platform for. The view that fills the window keeps one and
/// calls [`Self::follow`] in every render.
#[derive(Default)]
pub struct WindowBackdrop {
    asked: Option<WindowBackgroundAppearance>,
    #[cfg(windows)]
    glass: Option<Pane>,
}

impl WindowBackdrop {
    /// Brings the window's background in step with the theme. A `backed` window has an image
    /// behind it and is opaque to the desktop. A window whose glass has not drawn yet, or cannot,
    /// is blurred instead, so it never stands clear with nothing behind it.
    pub fn follow<T: 'static>(&mut self, backed: bool, window: &mut Window, cx: &mut Context<T>) {
        let theme = *cx.theme();
        let transparent = theme.transparent && !backed;
        let glass = theme.glass.filter(|_| WINDOW_GLASS && transparent);
        let appearance = match self.glaze(glass, theme.background.l < 0.5, window, cx) {
            true => WindowBackgroundAppearance::Transparent,
            false => backdrop(theme.blur_window || glass.is_some(), transparent),
        };
        if self.asked != Some(appearance) {
            self.asked = Some(appearance);
            window.set_background_appearance(appearance);
        }
    }

    /// Lays the glass behind the window or takes it away, and says whether it is on show.
    #[cfg(windows)]
    fn glaze<T: 'static>(
        &mut self,
        look: Option<GlassLook>,
        dark: bool,
        window: &Window,
        cx: &mut Context<T>,
    ) -> bool {
        let Some(look) = look else {
            self.glass = None;
            return false;
        };
        rf_glass::set_look(rf_glass::LookParams {
            frost: look.frost,
            tint: look.tint,
            refraction: look.refraction,
            saturation: look.saturation,
        });
        if self.glass.is_none() {
            self.glass = Pane::new(dark, window, cx);
        }
        self.glass.as_mut().is_some_and(|pane| pane.drawn(dark))
    }

    #[cfg(not(windows))]
    fn glaze<T: 'static>(
        &mut self,
        _: Option<GlassLook>,
        _: bool,
        _: &Window,
        _: &mut Context<T>,
    ) -> bool {
        false
    }
}

/// The glass behind one window, taken away when dropped. A glass that failed is kept, so the
/// window stays on the blur until the listener chooses glass again.
#[cfg(windows)]
struct Pane {
    handle: isize,
    dark: bool,
    _watch: Task<()>,
}

#[cfg(windows)]
impl Pane {
    fn new<T: 'static>(dark: bool, window: &Window, cx: &mut Context<T>) -> Option<Self> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        let handle = handle.hwnd.get();
        // A refusal is kept as the window's state, which the watch reads and logs.
        rf_glass::attach(handle, dark);
        Some(Self {
            handle,
            dark,
            _watch: watch(handle, cx),
        })
    }

    /// Keeps the tint in step with the theme and says whether the glass has drawn.
    fn drawn(&mut self, dark: bool) -> bool {
        if self.dark != dark {
            self.dark = dark;
            rf_glass::set_dark(self.handle, dark);
        }
        rf_glass::state(self.handle) == rf_glass::GlassState::Running
    }
}

#[cfg(windows)]
impl Drop for Pane {
    fn drop(&mut self) {
        rf_glass::detach(self.handle);
    }
}

/// Draws the view again whenever the glass starts or stops, which the engine decides on a thread
/// of its own.
#[cfg(windows)]
fn watch<T: 'static>(handle: isize, cx: &mut Context<T>) -> Task<()> {
    use rf_glass::GlassState;

    cx.spawn(async move |this, cx| {
        let mut last = GlassState::Starting;
        let mut wait = STARTING;
        loop {
            cx.background_executor().timer(wait).await;
            wait = (wait * 2).min(HELD);
            let state = rf_glass::state(handle);
            if state == last {
                continue;
            }
            if let GlassState::Failed(reason) = &state {
                log::warn!("window: cannot lay glass behind the window: {reason}");
            }
            let over = matches!(state, GlassState::Failed(_) | GlassState::Off);
            last = state;
            if this.update(cx, |_, cx| cx.notify()).is_err() || over {
                return;
            }
        }
    })
}
