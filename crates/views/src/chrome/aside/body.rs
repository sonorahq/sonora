//! The scroller of a synced lyrics sheet as a view of its own. The sheet works out every frame
//! what each of its rows shows, and the body builds the rows from that only when it changed. While
//! only the sung rows move, the body replays and those rows redraw alone inside it.

use std::time::Duration;

use gpui::prelude::*;

use gpui::{Context, Pixels, Point, SharedString, WeakEntity, Window};

use super::interlude::Interlude;
use super::rows::RowLook;
use super::sheet::{LyricsSheet, Touch};

/// Draws the scroller of a synced sheet from what the sheet last worked out for it.
pub(super) struct SheetBody {
    pub(super) sheet: WeakEntity<LyricsSheet>,
}

/// What the scroller of a synced sheet holds and how it scrolls, worked out by the sheet each
/// frame. Two equal plans draw the same scroller, and two that differ only in where the sung rows
/// stand in their song draw it alike but for those rows.
#[derive(Clone, PartialEq)]
pub(super) struct BodyPlan {
    pub(super) rows: Vec<Item>,
    pub(super) scroller: ScrollerLook,
    /// Where the scroll stood and how far the scroller was presented away from it.
    pub(super) scroll: (Point<Pixels>, Pixels, Point<Pixels>),
    /// Whether anything in the sheet moves on its own this frame besides the sung rows, which has
    /// the body draw again whatever it holds.
    pub(super) moving: bool,
}

/// How the scroller of a sheet is set up around its rows.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct ScrollerLook {
    /// Whether the sheet holds synced lines, which it scrolls itself.
    pub(super) synced: bool,
    /// Whether the sheet has anything on show, which lines its rows up at the start.
    pub(super) shown: bool,
    /// The room above the first row and below the last.
    pub(super) over: Pixels,
    pub(super) under: Pixels,
    /// The row the scroller holds in place as the rows reflow, if any.
    pub(super) kept: Option<usize>,
    /// Whether the scroller holds its place at all as the rows reflow.
    pub(super) hold: bool,
    /// Whether the scroller has to re-pin its kept line, as when rows wrapped or the top padding
    /// moved.
    pub(super) reflowed: bool,
    pub(super) bottom_inset: Pixels,
    pub(super) bar_clearance: Pixels,
    pub(super) gap: Pixels,
    pub(super) padding: Pixels,
    /// The verse size, which the faded edges are measured by.
    pub(super) verse: Pixels,
}

/// One row of a synced sheet.
#[derive(Clone, PartialEq)]
pub(super) enum Item {
    /// A row far off screen, which only takes its height.
    Spare(Pixels),
    /// The melody break before a line or after the last one, while its dots show.
    Break(BreakItem),
    /// A melody break that is not playing, which takes no room.
    Folded,
    /// A synced line, boxed since it is by far the largest row.
    Verse(Box<VerseItem>),
    /// The credit under the lines.
    Credit(CreditItem),
}

/// The melody break before the line `index`, one past the last for an outro, standing at `row` of
/// the sheet while its dots show.
#[derive(Clone, PartialEq)]
pub(super) struct BreakItem {
    pub(super) index: usize,
    pub(super) row: usize,
    /// Where the break starts in the song, which a click on it seeks to.
    pub(super) at: Duration,
    /// The dots, as the song stands in the break or left it.
    pub(super) interlude: Interlude,
    /// How tall the dots' room stands as it opens and closes.
    pub(super) room: Pixels,
    /// How much of the gap under the row is still shut, which the row gives back below it.
    pub(super) shut: Pixels,
    /// Whether the sheet reads from the right, which puts the dots against that edge.
    pub(super) mirrored: bool,
    /// Whether the dots glow where sung words do.
    pub(super) glow: bool,
    pub(super) touch: Touch,
    pub(super) translation: Pixels,
}

/// A synced line of the sheet.
#[derive(Clone, PartialEq)]
pub(super) struct VerseItem {
    pub(super) look: RowLook,
    pub(super) translation: Pixels,
    /// Whether the voice changed from the line before, which sets the line off by a margin.
    pub(super) traded: bool,
    pub(super) standing: Standing,
}

/// How a synced line stands in the sheet, which decides how its row is drawn.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Standing {
    /// It moves, changes its size or was not laid out yet, so it is built and measured anew.
    Moving,
    /// Nothing about it moves, so it replays what it drew last, as tall as it was laid out.
    Still(Pixels),
    /// Only the song moves in it, so it redraws alone, as tall as it was laid out, while the rest
    /// of the body replays.
    Sung(Pixels),
}

/// The credit under the lines of a sheet.
#[derive(Clone, PartialEq)]
pub(super) struct CreditItem {
    pub(super) from: SharedString,
    pub(super) link: Option<SharedString>,
    /// The submitter line and the profile it opens.
    pub(super) submitter: Option<(SharedString, SharedString)>,
    pub(super) by: Option<SharedString>,
    pub(super) translation: Pixels,
}

impl BodyPlan {
    /// Whether the song moves nothing in the body but the sung rows, which redraw on their own.
    pub(super) fn only_sings(&self) -> bool {
        self.rows.iter().all(|item| match item {
            Item::Verse(verse) => {
                matches!(verse.standing, Standing::Sung(_)) || verse.look.position.is_none()
            }
            Item::Break(_) => false,
            Item::Spare(_) | Item::Folded | Item::Credit(_) => true,
        })
    }

    /// Whether the body drawn from `self` can stand for one drawn from `next`, but for the sung
    /// rows of both, which redraw on their own.
    pub(super) fn alike(&self, next: &Self) -> bool {
        !next.moving
            && self.scroller == next.scroller
            && self.scroll == next.scroll
            && self.rows.len() == next.rows.len()
            && self.rows.iter().zip(&next.rows).all(|pair| match pair {
                (Item::Verse(was), Item::Verse(now))
                    if matches!(now.standing, Standing::Sung(_))
                        && was.standing == now.standing =>
                {
                    let mut moved = was.look;
                    moved.position = now.look.position;
                    moved == now.look
                        && was.translation == now.translation
                        && was.traded == now.traded
                }
                (was, now) => was == now,
            })
    }
}

impl Render for SheetBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.sheet.upgrade() {
            Some(sheet) => sheet.update(cx, |sheet, cx| sheet.build_body(window, cx)),
            None => gpui::Empty.into_any_element(),
        }
    }
}
