//! The rows of a lyrics sheet, each drawn as a cached view of its own, so a frame of the karaoke
//! sweep replays the settled verses rather than building them again.
//!
//! What a frame draws is decided on four levels, and one that has nothing new replays with all
//! the levels under it:
//!
//! - the sheet stays out of the frame while [`Stirs::only_sweeps`](super::stirs::Stirs) holds and
//!   has the sung rows follow the song by themselves,
//! - its body replays while [`BodyPlan::alike`](super::body::BodyPlan) finds the same rows at the
//!   same places, leaving out where the sung ones stand in the song,
//! - a row replays while its [`RowLook`] is the same and it stands still or is sung in place,
//!   which [`Standing`](super::body::Standing) says,
//! - a word of a sung row replays while the letters in its look are the same.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::*;

use gpui::{AnyElement, App, Entity, Hsla, Pixels, StyleRefinement, WeakEntity, Window};
use lyrics::romanize::Reading;

use super::sheet::{LyricsSheet, Sung, Touch};

/// Everything one synced line of a sheet draws, worked out by the sheet each frame. Two equal
/// looks of the same sheet draw the same row.
#[derive(Clone, Copy)]
pub(super) struct RowLook {
    pub(super) index: usize,
    /// The row of the sheet the line stands at, counting the melody breaks before it.
    pub(super) row: usize,
    /// The revision of the lyrics the look was made from, so a row of a sheet put up since never
    /// replays.
    pub(super) take: u64,
    pub(super) active: bool,
    pub(super) growing: bool,
    pub(super) shrinking: bool,
    pub(super) line_has_ended: bool,
    pub(super) primary_karaoke: bool,
    pub(super) size: Pixels,
    pub(super) tint: Hsla,
    pub(super) paint: Hsla,
    pub(super) sung: Sung,
    pub(super) touch: Touch,
    /// How far the voices behind the line show, from 0 to 1, or `None` for a line without any or
    /// far from the lead.
    pub(super) lanes: Option<f32>,
    pub(super) softness: f32,
    pub(super) row_blur: Pixels,
    /// How far the line has come in on a better sheet that rewrote it, 1 once it stands.
    pub(super) shown: f32,
    /// The playback position, for a row whose drawing follows it and `None` for any other.
    pub(super) position: Option<Duration>,
    pub(super) verse: Pixels,
    pub(super) lane_size: Pixels,
    pub(super) line_height: Pixels,
    pub(super) wrap_width: Pixels,
    pub(super) verse_pad: Pixels,
    pub(super) reading: Reading,
    /// Whether the verse shows its translation under the line.
    pub(super) translation: bool,
}

/// A settled line of a sheet drawn as a view of its own, which the sheet embeds cached while the
/// line stands still and builds through [`LyricsSheet::verse_line`] when it renders.
pub(super) struct VerseRow {
    sheet: WeakEntity<LyricsSheet>,
    look: RowLook,
    /// Whether the look changed since the row last rendered.
    fresh: bool,
}

/// The row views of a sheet, kept from one frame to the next while their lines stay settled.
#[derive(Default)]
pub(super) struct VerseRows {
    views: HashMap<usize, (Entity<VerseRow>, u64)>,
    turn: u64,
}

impl PartialEq for RowLook {
    fn eq(&self, other: &Self) -> bool {
        // A theme changes only together with a refresh of the window, which renders every
        // cached view, so the theme inside `sung` is left out.
        let (a, b) = (&self.sung, &other.sung);
        let sung = a.karaoke == b.karaoke
            && a.lane == b.lane
            && a.reading == b.reading
            && a.karaoke_tint == b.karaoke_tint
            && a.rise == b.rise
            && a.rise_steps == b.rise_steps
            && a.swell == b.swell
            && a.off_grid == b.off_grid
            && a.glow == b.glow
            && a.pace == b.pace
            && a.fit == b.fit
            && a.size == b.size
            && a.verse == b.verse
            && a.mirrored == b.mirrored;
        sung && self.index == other.index
            && self.row == other.row
            && self.take == other.take
            && self.active == other.active
            && self.growing == other.growing
            && self.shrinking == other.shrinking
            && self.line_has_ended == other.line_has_ended
            && self.primary_karaoke == other.primary_karaoke
            && self.size == other.size
            && self.tint == other.tint
            && self.paint == other.paint
            && self.touch == other.touch
            && self.lanes == other.lanes
            && self.softness == other.softness
            && self.row_blur == other.row_blur
            && self.shown == other.shown
            && self.position == other.position
            && self.verse == other.verse
            && self.lane_size == other.lane_size
            && self.line_height == other.line_height
            && self.wrap_width == other.wrap_width
            && self.verse_pad == other.verse_pad
            && self.reading == other.reading
            && self.translation == other.translation
    }
}

impl VerseRows {
    /// Places the row `look` describes as its view, cached at the `height` it was laid out at
    /// last frame, so it replays what it drew then. A row whose look changed since, or that had
    /// no view yet, answers `None` and is built inline by the sheet this frame.
    pub(super) fn place(
        &mut self,
        look: &RowLook,
        height: Pixels,
        sheet: WeakEntity<LyricsSheet>,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let turn = self.turn;
        let (view, changed) = match self.views.get_mut(&look.index) {
            Some((view, drawn)) if *drawn != turn => {
                *drawn = turn;
                let changed = view.update(cx, |view, _| {
                    let changed = view.look != *look;
                    view.look = *look;
                    changed
                });
                (view.clone(), changed)
            }
            _ => {
                let view = cx.new(|_| VerseRow::new(sheet, look));
                self.views.insert(look.index, (view.clone(), turn));
                (view, true)
            }
        };
        (!changed).then(|| {
            view.cached(StyleRefinement::default().flex_none().w_full().h(height))
                .movable()
                .into_any_element()
        })
    }

    /// Ends a frame of the sheet, dropping the views of rows it did not place.
    pub(super) fn finish(&mut self) {
        let turn = self.turn;
        self.views.retain(|_, (_, drawn)| *drawn == turn);
        self.turn += 1;
    }

    /// Forgets every row, for a sheet put up in place of the one they drew.
    pub(super) fn clear(&mut self) {
        self.views.clear();
    }
}

impl VerseRow {
    /// The row of `sheet` that `look` describes, not rendered yet.
    pub(super) fn new(sheet: WeakEntity<LyricsSheet>, look: &RowLook) -> Self {
        Self {
            sheet,
            look: *look,
            fresh: true,
        }
    }

    /// Whether the row has something new to draw since it last rendered.
    pub(super) fn fresh(&self) -> bool {
        self.fresh
    }

    /// Moves a sung row on to `position`, with everything else about it as it was.
    pub(super) fn sing(&mut self, position: Duration) {
        self.look.position = Some(position);
        self.fresh = true;
    }

    /// Hands the row what to draw, and answers whether that changed since it last rendered.
    pub(super) fn set_look(&mut self, look: &RowLook) -> bool {
        self.fresh |= self.look != *look;
        self.look = *look;
        self.fresh
    }
}

impl Render for VerseRow {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        self.fresh = false;
        let Some(sheet) = self.sheet.upgrade() else {
            return gpui::Empty.into_any_element();
        };
        let look = self.look;
        sheet
            .update(cx, |sheet, cx| {
                if look.position.is_some() {
                    sheet.sing_on(window, cx);
                }
                sheet.verse_line(&look, window, cx)
            })
            .into_any_element()
    }
}
