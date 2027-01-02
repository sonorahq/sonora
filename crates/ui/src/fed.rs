use gpui::{Entity, Render, StyleRefinement, ViewElement, Window};

use crate::artwork::prefetching;

/// Draws a view through its cache when its owner hands it what to show, instead of something
/// notifying it. A scroll then moves what the view drew before.
pub trait Fed<V: Render> {
    /// Draws the view at `place`, again whenever its owner draws for more than a scroll. `changed`
    /// only has to cover what the owner decides while it draws, since anything else that changes
    /// notifies the owner. Call it while the owner renders, which is when gpui knows why.
    fn fed(self, place: StyleRefinement, changed: bool, window: &Window) -> ViewElement<Entity<V>>;

    /// Draws the view at `place`, again only when `changed`. For an owner that compared everything
    /// the view shows with what it showed last.
    fn compared(self, place: StyleRefinement, changed: bool) -> ViewElement<Entity<V>>;
}

impl<V: Render> Fed<V> for Entity<V> {
    #[track_caller]
    fn fed(self, place: StyleRefinement, changed: bool, window: &Window) -> ViewElement<Entity<V>> {
        self.compared(place, changed || !window.only_scrolled())
    }

    #[track_caller]
    fn compared(self, place: StyleRefinement, changed: bool) -> ViewElement<Entity<V>> {
        match prefetching() {
            // A prefetch lays out without drawing, where a cached view asks for none of its covers.
            true => ViewElement::new(self),
            false => self.cached(place).stale(changed),
        }
    }
}
