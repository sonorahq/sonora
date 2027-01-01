//! Laying elements out unseen, so the covers inside are ready before they scroll in.

use super::cache::{ArtworkCache, ArtworkKey};
use super::decode::Picture;
use gpui::{AnyElement, App, Window};
use std::cell::{Cell, RefCell};

thread_local! {
    /// Set while `prefetch` lays out rows that will not be drawn.
    static PREFETCHING: Cell<bool> = const { Cell::new(false) };
    /// The covers laid out by `prefetch` that were not ready yet.
    static MISSED: RefCell<Vec<ArtworkKey>> = const { RefCell::new(Vec::new()) };
}

/// How far past each edge of a scrolled region rows are laid out unseen so their covers load
/// before they scroll in, as a share of the region's length.
pub const PREFETCH_REACH: f32 = 0.5;

/// Lays out `element` without drawing it, so the covers inside start loading before it
/// scrolls into view. Those loads take at most `PREFETCH_PENDING` of the slots, so a cover
/// already on screen never waits behind one that is not. Answers the covers that were not ready.
/// Laying the element out again gains nothing once none of them is missing, until
/// [`artwork_departures`] moves.
pub fn prefetch(mut element: AnyElement, window: &mut Window, cx: &mut App) -> Missing {
    let outer = PREFETCHING.replace(true);
    let mut missed = MISSED.take();
    element.request_layout(window, cx);
    PREFETCHING.set(outer);
    let missing = MISSED.take();
    if outer {
        missed.extend(missing.iter().cloned());
    }
    MISSED.set(missed);
    Missing(missing)
}

/// Runs `ask` as if for an element laid out by [`prefetch`], so what it loads takes only the slots
/// that covers on screen leave free.
pub(super) fn ahead<T>(ask: impl FnOnce() -> T) -> T {
    let outer = PREFETCHING.replace(true);
    let answer = ask();
    PREFETCHING.set(outer);
    answer
}

/// Notes that a prefetched element asked for `picture` at `edge` and it was not ready.
pub(super) fn note_missed(picture: &Picture, edge: u32) {
    MISSED.with_borrow_mut(|missed| missed.push((picture.clone(), edge)));
}

/// The covers a prefetched element still waits for.
pub struct Missing(Vec<ArtworkKey>);

impl Missing {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Asks for the covers again, as laying the element out again would, and forgets the ones
    /// that are ready.
    pub(crate) fn ask_again(&mut self, window: &mut Window, cx: &mut App) {
        let outer = PREFETCHING.replace(true);
        ArtworkCache::entity(cx).update(cx, |cache, cx| {
            self.0
                .retain(|(picture, edge)| cache.load_at(picture, *edge, window, cx).is_none());
        });
        PREFETCHING.set(outer);
    }
}

/// Whether `prefetch` is laying out what is being built, which will not be drawn. An element
/// that draws a view through `cached` has to render it plainly then, as [`Fed`](crate::Fed) does,
/// since a cached view is laid out without rendering and so would load no covers.
pub fn prefetching() -> bool {
    PREFETCHING.get()
}
