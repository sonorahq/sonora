use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ElementId, GlobalElementId, HighlightStyle, InspectorElementId, LayoutId, Pixels,
    SharedString, Window,
};

use crate::runout::{Copy, Cut, Runout, Runs, Strip, covered, reads_rtl, runs_out};
use crate::soft::Letters;
use crate::tooltip::Perch;

/// A line of text that fades out where there is no room for its end, in place of an ellipsis, and
/// runs past once while the pointer rests on it. Its parent needs `min_w_0` to give it less room
/// than it asks for, and no clip or wrapping of its own.
///
/// Text that fits takes no hitbox, listener or element state, so it costs what plain text costs.
/// `id` keeps the run across frames and only has to be unique among the siblings under the
/// nearest parent with an id. While motion is reduced a tooltip shows the whole text instead.
pub struct ClippedText {
    id: ElementId,
    text: SharedString,
    letters: Letters,
    highlights: Rc<[(Range<usize>, HighlightStyle)]>,
    runs: Runs,
    perch: Perch,
    quiet: bool,
}

impl ClippedText {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self {
            id: id.into(),
            letters: Letters::new(text.clone()),
            text,
            highlights: Rc::default(),
            runs: Runs::default(),
            perch: Perch::Below,
            quiet: false,
        }
    }

    /// Styles byte ranges of the text, as `StyledText::with_highlights` does.
    pub fn highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        self.highlights = highlights.into_iter().collect();
        self.letters = self.letters.highlights(self.highlights.clone());
        self
    }

    /// Runs past again and again on its own, with a rest before each run. It is for the few texts
    /// that stand alone, such as the playing song, since a list full of them would never be still.
    pub fn marquee(mut self) -> Self {
        self.runs = Runs::Always;
        self
    }

    /// Where the tooltip sits. `Perch::Follow` is not meant for it and falls back to below.
    pub fn perch(mut self, perch: Perch) -> Self {
        self.perch = match perch {
            Perch::Follow => Perch::Below,
            perch => perch,
        };
        self
    }

    /// With `quiet`, draws the text without a tooltip, for text under an element whose own
    /// tooltip says something more useful.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    fn strip(&self, width: Pixels, window: &Window) -> Strip {
        let (text, highlights) = (self.text.clone(), self.highlights.clone());
        Strip {
            content: Rc::new(move |_: Copy, _, _| {
                Letters::new(text.clone())
                    .highlights(highlights.clone())
                    .into_any_element()
            }),
            width: covered(width, window),
            rtl: reads_rtl(&self.text),
            layered: self.letters.pictured(),
        }
    }
}

impl Element for ClippedText {
    type RequestLayoutState = ();
    type PrepaintState = Option<(Strip, Cut)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.letters.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let width = self.letters.width();
        if !runs_out(width, bounds.size.width) {
            self.letters
                .prepaint(None, inspector_id, bounds, state, window, cx);
            return None;
        }
        let strip = self.strip(width, window);
        let home = strip.home(bounds);
        self.letters
            .prepaint(None, inspector_id, home, state, window, cx);
        let cut = Runout {
            id: self.id.clone(),
            text: self.text.clone(),
            strip: strip.clone(),
            runs: self.runs,
            perch: (!self.quiet).then_some(self.perch),
        }
        .prepaint(bounds, window, cx);
        Some((strip, cut))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        cut: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let letters = &mut self.letters;
        let mut draw = |window: &mut Window, cx: &mut App| {
            letters.paint(None, inspector_id, bounds, state, &mut (), window, cx);
        };
        match cut {
            Some((strip, cut)) => cut.paint(window, cx, |window, cx| {
                strip
                    .lane(bounds)
                    .paint(strip.layered, window, |window| draw(window, cx));
            }),
            None => draw(window, cx),
        }
    }
}
