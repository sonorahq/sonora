//! Where the pages one view shows in turn were scrolled to, so Back lands where the listener left.

use gpui::{Pixels, Point, ScrollHandle};
use state::Recent;

/// How many places are kept.
const KEPT: usize = 16;

/// The places of the pages a view tells apart by `K`, over the one scroller it draws them in.
pub(crate) struct Places<K> {
    scroll: ScrollHandle,
    kept: Recent<K, Point<Pixels>>,
}

impl<K: PartialEq> Places<K> {
    pub(crate) fn new(scroll: ScrollHandle) -> Self {
        Self {
            scroll,
            kept: Recent::new(KEPT),
        }
    }

    /// Moves the scroller from the page `left` to the page `to`: to where that one was left when
    /// it is `resumed`, and to its top otherwise.
    pub(crate) fn turn(&mut self, left: Option<K>, to: Option<&K>, resumed: bool) {
        if let Some(left) = left {
            self.kept.put(left, self.scroll.offset());
        }
        let place = to.filter(|_| resumed).and_then(|to| self.kept.get(to));
        self.scroll.set_offset(place.copied().unwrap_or_default());
    }
}
