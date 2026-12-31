use std::collections::HashSet;

use gpui::{AnyView, App, Entity, EntityId, Render, Window};

/// A dialog, prompt or menu that stands over the shells and draws nothing while it is closed.
pub(crate) trait Overlay: Render {
    /// Whether the overlay shows anything now, read from the same state its render reads.
    fn open(&self, window: &Window, cx: &App) -> bool;
}

/// Mounts overlays only while they are open, so a frame drawn for anything else never builds
/// the closed ones. An overlay stays mounted for one frame after it closes, which lets its
/// render hand the focus back. A closed overlay is left out of the tree, so its own notify no
/// longer reaches the window through it: the owner reads [`Overlay::open`] on every frame,
/// which marks what it reads as seen and draws a frame when that changes.
#[derive(Default)]
pub(crate) struct Overlays {
    /// The overlays mounted last frame.
    drawn: HashSet<EntityId>,
}

impl Overlays {
    /// Whether no dialog, prompt or menu is drawn over the shells.
    pub(crate) fn is_empty(&self) -> bool {
        self.drawn.is_empty()
    }

    /// `overlay` as a child to draw this frame, or `None` while it is closed.
    pub(crate) fn mount<V: Overlay>(
        &mut self,
        overlay: &Entity<V>,
        window: &Window,
        cx: &App,
    ) -> Option<AnyView> {
        let id = overlay.entity_id();
        let open = overlay.read(cx).open(window, cx);
        let mounted = match open {
            true => {
                self.drawn.insert(id);
                true
            }
            false => self.drawn.remove(&id),
        };
        mounted.then(|| overlay.clone().into())
    }
}
