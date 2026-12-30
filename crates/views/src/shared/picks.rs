use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Entity, MouseDownEvent, Pixels, SharedString, Window, div};
use music::{GenreItem, Track};
use state::Playback;
use ui::{ActiveTheme as _, Button, Card, Label, snapped};

use crate::shared::cards;
use crate::shared::shelves::{self, PagedHead, Slots, Strip};
use crate::shared::track_card::{ContextHandler, StartHandler, TrackCard};

/// How many rows a column of the deck holds unless the screen asks for another depth.
pub(crate) const ROWS: usize = 5;
const MAX_COLUMNS: usize = 3;
const MIN_COLUMN_WIDTH: Pixels = gpui::px(280.);
/// The room between two rows of a column.
const ROW_GAP: Pixels = gpui::px(4.);

fn column_count(width: Pixels) -> usize {
    ((width / MIN_COLUMN_WIDTH).floor().max(1.) as usize).min(MAX_COLUMNS)
}

/// What the deck lists: a run of tracks that queue together, or shelf items of any kind that
/// each stand alone.
enum Rows {
    Tracks(Rc<Vec<Track>>),
    Mixed(Rc<Vec<GenreItem>>),
}

impl Rows {
    fn len(&self) -> usize {
        match self {
            Self::Tracks(tracks) => tracks.len(),
            Self::Mixed(items) => items.len(),
        }
    }
}

/// Songs or shelf items as list rows under a title, in columns that scroll sideways, see
/// [`RowRail`]. An empty deck says so in place of its rows.
#[derive(IntoElement)]
pub(crate) struct Picks {
    id: &'static str,
    title: &'static str,
    action: Option<Button>,
    vacancy: &'static str,
    rows: Rows,
    playback: Entity<Playback>,
    width: Pixels,
    subject: u64,
    depth: usize,
    detailed: bool,
    credited: bool,
    loading: bool,
    on_context_menu: Option<ContextHandler>,
    on_start: Option<StartHandler>,
}

impl Picks {
    pub(crate) fn new(
        id: &'static str,
        tracks: Rc<Vec<Track>>,
        playback: Entity<Playback>,
        width: Pixels,
    ) -> Self {
        Self {
            id,
            title: "",
            action: None,
            vacancy: "",
            rows: Rows::Tracks(tracks),
            playback,
            width,
            subject: 0,
            depth: ROWS,
            detailed: false,
            credited: false,
            loading: false,
            on_context_menu: None,
            on_start: None,
        }
    }

    /// A deck of shelf items rather than tracks: each row plays or opens on its own, so
    /// `on_start` goes unused, and `on_context_menu` still names the row by its place.
    pub(crate) fn mixed(
        id: &'static str,
        items: Rc<Vec<GenreItem>>,
        playback: Entity<Playback>,
        width: Pixels,
    ) -> Self {
        Self {
            id,
            title: "",
            action: None,
            vacancy: "",
            rows: Rows::Mixed(items),
            playback,
            width,
            subject: 0,
            depth: ROWS,
            detailed: false,
            credited: false,
            loading: false,
            on_context_menu: None,
            on_start: None,
        }
    }

    pub(crate) fn action(mut self, action: Option<Button>) -> Self {
        self.action = action;
        self
    }

    pub(crate) fn title(mut self, key: &'static str) -> Self {
        self.title = key;
        self
    }

    pub(crate) fn vacancy(mut self, key: &'static str) -> Self {
        self.vacancy = key;
        self
    }

    /// Holds `rows` rows in each column rather than five, for a deck that should stand lower.
    pub(crate) fn rows(mut self, rows: usize) -> Self {
        self.depth = rows.max(1);
        self
    }

    pub(crate) fn detailed(mut self) -> Self {
        self.detailed = true;
        self
    }

    /// Names the artists on every detailed row, for a deck of songs by different artists.
    pub(crate) fn credited(mut self) -> Self {
        self.credited = true;
        self
    }

    pub(crate) fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    /// Starts the deck over at its first column when `subject`, what it shows, changes.
    pub(crate) fn subject(mut self, subject: impl std::hash::Hash) -> Self {
        self.subject = shelves::hashed(subject);
        self
    }

    pub(crate) fn on_context_menu(
        mut self,
        handler: impl Fn(usize, &MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Some(Rc::new(handler));
        self
    }

    pub(crate) fn on_start(mut self, handler: impl Fn(usize, &mut App) + 'static) -> Self {
        self.on_start = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Picks {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            title,
            action,
            vacancy,
            rows,
            playback,
            width,
            subject,
            depth,
            detailed,
            credited,
            loading,
            on_context_menu,
            on_start,
        } = self;
        let title = i18n::lookup(title, None);
        let count = rows.len();
        if count == 0 && !loading {
            return div()
                .w_full()
                .flex()
                .flex_col()
                .child(PagedHead::new(id, title).action(action).pb_3())
                .child(
                    Label::new(i18n::lookup(vacancy, None))
                        .vacant()
                        .spoken(SharedString::from(format!("{id}-vacancy"))),
                )
                .into_any_element();
        }

        let rail = RowRail::new(id, 0, title, width)
            .action(action)
            .depth(depth)
            .subject(subject);
        let rail = match rows {
            _ if count == 0 => rail,
            Rows::Tracks(tracks) => rail.rows(count, move |place, _, cx| {
                (place < tracks.len()).then(|| {
                    TrackCard::new(id, place, tracks.clone(), playback.clone())
                        .detailed(detailed)
                        .credited(credited)
                        .context(on_context_menu.clone())
                        .start(on_start.clone())
                        .render(cx)
                })
            }),
            Rows::Mixed(items) => rail.rows(count, move |place, _, cx| {
                let context = on_context_menu.clone();
                let card = cards::listed((id, place), items.get(place)?, &playback, cx)
                    .aria_position_in_set(place + 1)
                    .aria_size_of_set(count)
                    .when_some(context, |card, handler| {
                        card.menu(move |event, window, cx| handler(place, event, window, cx))
                    });
                Some(card)
            }),
        };
        // the rail reaches past the content to fade its rows out across the page inset
        div()
            .mx(-cx.theme().metrics.inset)
            .child(rail)
            .into_any_element()
    }
}

/// Draws the row at a place once its column scrolls into view, or nothing once what it stood for
/// is gone.
type DrawRow = Box<dyn Fn(usize, &mut Window, &mut App) -> Option<Card>>;

/// List rows in columns that scroll sideways, up to three of them side by side. Its rows stand on
/// the page without a frame. A rail given no rows stands in for them with placeholders while they
/// are on their way.
#[derive(IntoElement)]
pub(crate) struct RowRail {
    tag: &'static str,
    place: usize,
    title: SharedString,
    width: Pixels,
    rows: Option<(usize, DrawRow)>,
    subject: u64,
    aimed: Option<usize>,
    tall: bool,
    /// How many rows a column holds.
    depth: usize,
    action: Option<Button>,
}

impl RowRail {
    /// A rail under `title`, unique on its page by `tag` and `place`, laid out across content
    /// `width` wide. It fills its parent, which reaches past the content by the page inset on
    /// either side.
    pub(crate) fn new(tag: &'static str, place: usize, title: SharedString, width: Pixels) -> Self {
        Self {
            tag,
            place,
            title,
            width,
            rows: None,
            subject: 0,
            aimed: None,
            tall: false,
            depth: ROWS,
            action: None,
        }
    }

    /// Starts the rail over at its first column when `subject`, what it shows, changes.
    pub(crate) fn subject(mut self, subject: impl std::hash::Hash) -> Self {
        self.subject = shelves::hashed(subject);
        self
    }

    /// Keeps the row `aimed`, which the keyboard stands on, in view.
    pub(crate) fn aimed(mut self, aimed: Option<usize>) -> Self {
        self.aimed = aimed;
        self
    }

    /// Stands as tall as a full column however few rows there are, for a rail that more rows are
    /// on their way to.
    pub(crate) fn tall(mut self, tall: bool) -> Self {
        self.tall = tall;
        self
    }

    /// Holds `depth` rows in each column rather than [`ROWS`].
    fn depth(mut self, depth: usize) -> Self {
        self.depth = depth.max(1);
        self
    }

    /// Places a button at the right of the title, before the pager.
    fn action(mut self, action: Option<Button>) -> Self {
        self.action = action;
        self
    }

    /// Fills the rail with `count` rows, each drawn by `draw`.
    pub(crate) fn rows(
        mut self,
        count: usize,
        draw: impl Fn(usize, &mut Window, &mut App) -> Option<Card> + 'static,
    ) -> Self {
        self.rows = Some((count, Box::new(draw)));
        self
    }

    /// Where row `row` of a column starts and ends below the top of the rail.
    pub(crate) fn span(row: usize, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let tall = snapped(cx.theme().metrics.list_row, window);
        let top = Strip::lead(window, cx) + (tall + ROW_GAP) * row as f32;
        (top, top + tall)
    }
}

impl RenderOnce for RowRail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            tag,
            place,
            title,
            width,
            rows,
            subject,
            aimed,
            tall,
            depth,
            action,
        } = self;
        let theme = *cx.theme();
        let across = column_count(width);
        let bleed = theme.metrics.pad;
        let column = (width - theme.metrics.inset * (across - 1) as f32) / across as f32;
        let count = rows.as_ref().map(|(count, _)| *count);
        let deep = match (count, tall) {
            (Some(count), false) => count.clamp(1, depth),
            _ => depth,
        };
        let row = snapped(theme.metrics.list_row, window);
        let slots = Slots {
            wide: column + bleed * 2.,
            across,
            tall: row * deep as f32 + ROW_GAP * (deep - 1) as f32,
            bleed,
        };
        let stack = || div().flex().flex_col().gap(ROW_GAP);
        let strip = match rows {
            None => Strip::new(tag, place, title, width, slots, move |column, _, _| {
                stack()
                    .children((0..depth).map(|row| skeleton(tag, column * depth + row)))
                    .into_any_element()
            }),
            Some((count, draw)) => Strip::new(
                tag,
                place,
                title,
                width,
                slots,
                move |column, window, cx| {
                    let first = column * depth;
                    let rows: Vec<Card> = (first..(first + depth).min(count))
                        .filter_map(|place| draw(place, window, cx))
                        .map(Card::hugging)
                        .collect();
                    stack().children(rows).into_any_element()
                },
            )
            .items(count.div_ceil(depth)),
        };
        strip
            .subject(subject)
            .action(action)
            .aimed(aimed.map(|row| row / depth))
    }
}

fn skeleton(id: &'static str, place: usize) -> Card {
    Card::skeleton((id, place))
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::column_count;

    #[test]
    fn columns_follow_width_and_stop_at_three() {
        assert_eq!(column_count(px(279.)), 1);
        assert_eq!(column_count(px(560.)), 2);
        assert_eq!(column_count(px(840.)), 3);
        assert_eq!(column_count(px(2_000.)), 3);
    }
}
