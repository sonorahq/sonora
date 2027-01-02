use gpui::prelude::*;
use gpui::{
    AnyElement, App, Axis, Context, Div, ElementId, Entity, Pixels, SharedString, StyleRefinement,
    WeakEntity, Window, div, px, svg,
};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::rc::Rc;

use i18n::t;
use logic::home::PLAYED_TITLE;
use music::{Genre, GenreItem, GenreSection, SectionLink};
use router::{Destination, Link as _};
use state::Playback;
use ui::{
    ActiveTheme as _, Button, Card, Deck, Hold, Label, Mode, PageDots, RailScroll, Skeleton,
    Smooth as _, Text, snapped, tabular,
};

use crate::shared::album_grid::{CardGrid, CardLayout};
use crate::shared::cards;

/// The narrowest a column of a list stands.
const LANE: Pixels = px(260.);
const LANES: usize = 5;
const ROWS: usize = 3;
/// How far from a page's place a rail may stand and still count as standing on it. Layout rounds
/// the rail and its cards to device pixels, so a rail at its end can rest a little short of where
/// its last page starts.
const STEADY: Pixels = px(2.);
const PENDING: usize = 3;
pub(crate) const RAIL_GAP: Pixels = px(16.);
pub(crate) const STACK_GAP: Pixels = px(32.);
const LANE_GAP: Pixels = px(8.);
const HEADING_GAP: Pixels = px(12.);
const LEADING: f32 = 1.4;
const HEADING: Pixels = px(140.);
const RAIL_STATE: SharedString = SharedString::new_static("rail-state");
/// The hover group of a shelf heading that opens a page, which lights its chevron.
const MORE: &str = "shelf-more";

/// The most shelves a page can have and still show each of them whole. Past that the page is long
/// enough already, and its shelves scroll sideways.
pub(crate) const SPARSE: usize = 2;

pub(crate) struct Shelves {
    id: &'static str,
    playback: Entity<Playback>,
    /// Counts the resets, so the rails of a new set of sections start over at their first card.
    generation: u64,
    /// Whether a shelf with more cards than fit across shows them all in rows, instead of
    /// behind a sideways scroller.
    whole: bool,
}

impl Shelves {
    pub(crate) fn new(id: &'static str, playback: Entity<Playback>) -> Self {
        Self {
            id,
            playback,
            generation: 0,
            whole: false,
        }
    }

    /// Shows every card of a crowded shelf in rows rather than in a sideways scroller, for a
    /// page with so few shelves that scrolling one sideways would leave the rest of it empty.
    /// The cards are not virtualized, so this is for shelves of a few dozen.
    pub(crate) fn whole(&mut self, whole: bool) {
        self.whole = whole;
    }

    fn tag(&self, kind: &str, place: usize) -> SharedString {
        part(self.id, kind, Some(place))
    }

    /// Draws loading rows through the page edges, with their headings inside the content inset.
    pub(crate) fn pending(&self, width: Pixels, window: &Window, cx: &App) -> Vec<AnyElement> {
        let theme = *cx.theme();
        let layout = CardGrid::layout(width, window, cx);

        (0..PENDING)
            .map(|shelf| {
                div()
                    .flex()
                    .flex_col()
                    .mx(-theme.metrics.inset)
                    .gap_3()
                    .child(
                        Skeleton::new()
                            .mx(theme.metrics.inset)
                            .w(HEADING)
                            .h(theme.text(Text::Large))
                            .smooth(theme.radius),
                    )
                    .child(skeletons(
                        width,
                        layout.card,
                        layout.columns,
                        theme.metrics.inset,
                        |place| self.tag("pending", shelf * 100 + place),
                    ))
                    .into_any_element()
            })
            .collect()
    }

    pub(crate) fn reset(&mut self) {
        self.generation += 1;
    }

    /// Virtualizes full-width sections while keeping headings and lists inside the content inset.
    pub(crate) fn render(
        &mut self,
        sections: Rc<Vec<GenreSection>>,
        mode: Mode,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heights: Vec<Pixels> = sections
            .iter()
            .map(|section| self.height(section, mode, width, window, cx))
            .collect();
        let me = cx.entity().downgrade();

        let stack = Deck::new(self.tag("stack", 0))
            .hold()
            .rows(heights)
            .gap(STACK_GAP)
            .replayed()
            .draw(move |place, window, cx| {
                let Some(view) = me.upgrade() else {
                    return div().into_any_element();
                };
                let Some(section) = sections.get(place) else {
                    return div().into_any_element();
                };
                let holder = view.downgrade();
                let shelves = view.read(cx);

                match mode {
                    Mode::Grid if shelves.whole => shelves.rows(place, section, width, window, cx),
                    Mode::Grid => shelves.rail(place, &sections, width, &holder),
                    Mode::List => shelves.lane(place, section, width, window, cx),
                }
            });

        // Sections span the page so the deck's row clips do not cut off sideways cards.
        div()
            .relative()
            .mx(-cx.theme().metrics.inset)
            .child(stack)
            .into_any_element()
    }

    fn height(
        &self,
        section: &GenreSection,
        mode: Mode,
        width: Pixels,
        window: &Window,
        cx: &App,
    ) -> Pixels {
        let theme = *cx.theme();
        let head = head(window, cx) + HEADING_GAP;
        let body = match mode {
            Mode::Grid => {
                let tiles = Tiles::of(section);
                let layout = tiles.layout(width, window, cx);
                let tall = tiles.tall(layout.card, window, cx);
                let rows = match self.whole {
                    true => section.items.len().div_ceil(layout.columns).max(1),
                    false => 1,
                };
                tall * rows as f32 + RAIL_GAP * (rows - 1) as f32
            }
            Mode::List => {
                let lanes = lanes(width);
                let rows = self.listed(section, lanes).div_ceil(lanes);
                let row = snapped(theme.metrics.list_row, window);
                row * rows as f32 + LANE_GAP * rows.saturating_sub(1) as f32
            }
        };

        head + body
    }

    /// How many of a section's items its list shows across `lanes` columns: the first `ROWS`
    /// rows of a shelf, or all of them where shelves are shown whole.
    fn listed(&self, section: &GenreSection, lanes: usize) -> usize {
        match self.whole {
            true => section.items.len(),
            false => section.items.len().min(lanes * ROWS),
        }
    }

    /// Lays out a section as inset columns without horizontal scrolling.
    fn lane(
        &self,
        place: usize,
        section: &GenreSection,
        width: Pixels,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let lanes = lanes(width);
        let total = self.listed(section, lanes);
        let cards = section
            .items
            .iter()
            .take(total)
            .enumerate()
            .map(|(index, item)| {
                self.card((place, index), item, cx)
                    .bg(cx.theme().secondary)
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(total)
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .px(cx.theme().metrics.inset)
            .gap_3()
            .child(
                PagedHead::new(self.id, i18n::translate(&section.title))
                    .place(place)
                    .more(destination(section))
                    .h(head(window, cx)),
            )
            .child(spread(cards, lanes))
            .into_any_element()
    }

    /// A section's heading over all of its cards, in as many rows of the card grid as they take.
    fn rows(
        &self,
        place: usize,
        section: &GenreSection,
        width: Pixels,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let layout = Tiles::of(section).layout(width, window, cx);
        let total = section.items.len();
        let rows = section
            .items
            .chunks(layout.columns)
            .enumerate()
            .map(|(row, items)| {
                CardGrid::new(layout).children(items.iter().enumerate().map(|(column, item)| {
                    let index = row * layout.columns + column;
                    self.card((place, index), item, cx)
                        .tile(layout.card)
                        .flat()
                        .aria_position_in_set(index + 1)
                        .aria_size_of_set(total)
                        .into_any_element()
                }))
            });

        div()
            .flex()
            .flex_col()
            .px(cx.theme().metrics.inset)
            .gap_3()
            .child(
                PagedHead::new(self.id, i18n::translate(&section.title))
                    .place(place)
                    .more(destination(section))
                    .h(head(window, cx)),
            )
            .child(div().flex().flex_col().gap(RAIL_GAP).children(rows))
            .into_any_element()
    }

    /// A section's heading over its cards in a sideways scroller.
    fn rail(
        &self,
        place: usize,
        sections: &Rc<Vec<GenreSection>>,
        width: Pixels,
        me: &WeakEntity<Self>,
    ) -> AnyElement {
        let Some(section) = sections.get(place) else {
            return div().into_any_element();
        };
        let feed = sections.clone();
        let drawn = me.clone();

        let mut rail = CardRail::new(self.id, place, i18n::translate(&section.title), width);
        rail.kind = Tiles::of(section);
        rail.subject(self.generation)
            .more(destination(section))
            .cards(section.items.len(), move |index, _, cx| {
                let view = drawn.upgrade()?;
                let item = feed.get(place)?.items.get(index)?;
                Some(view.read(cx).card((place, index), item, cx))
            })
            .into_any_element()
    }

    /// The card of the item at `index` of the shelf at `place`.
    fn card(&self, (place, index): (usize, usize), item: &GenreItem, cx: &App) -> Card {
        cards::item_card((self.tag("item", place), index), item, &self.playback, cx)
    }
}

/// Genres as plates in rows that fill `width`. Only the rows in view are built. A picture that
/// several of them share tells none of them apart, so those stand on lights of their own.
pub(crate) fn plates(
    id: &'static str,
    genres: Rc<Vec<Genre>>,
    width: Pixels,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let layout = CardGrid::plates(width, window, cx);
    let columns = layout.columns;
    let rows = genres.len().div_ceil(columns);
    let mut seen = HashSet::new();
    let shared: HashSet<String> = genres
        .iter()
        .filter_map(|genre| genre.cover.as_deref())
        .filter(|cover| !seen.insert(*cover))
        .map(str::to_owned)
        .collect();

    Deck::new(id)
        .hold_items((0..rows).map(|row| row * columns))
        .rows((0..rows).map(|_| Card::plate_height(layout.card)))
        .gap(layout.gap)
        .replayed()
        .draw(move |row, _, _| {
            let first = row * columns;
            let cells = (first..(first + columns).min(genres.len())).map(|index| {
                let genre = &genres[index];
                let cover = genre.cover.clone().filter(|cover| !shared.contains(cover));
                cards::genre_card((id, index), genre)
                    .cover(cover)
                    .tile(layout.card)
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(genres.len())
                    .into_any_element()
            });

            CardGrid::new(layout).children(cells).into_any_element()
        })
        .into_any_element()
}

/// How many columns a list `width` wide lays out.
pub(crate) fn lanes(width: Pixels) -> usize {
    ((width / LANE).floor().max(1.) as usize).min(LANES)
}

fn spread(cards: Vec<AnyElement>, lanes: usize) -> Div {
    let mut columns: Vec<Vec<AnyElement>> = (0..lanes).map(|_| Vec::new()).collect();
    for (place, card) in cards.into_iter().enumerate() {
        columns[place % lanes].push(card);
    }

    div()
        .flex()
        .w_full()
        .gap_2()
        .children(columns.into_iter().map(|column| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap_2()
                .children(column)
        }))
}

/// How tall the line of a shelf or panel heading stands, measured the way gpui lays out the
/// heading's text, so paging arrows beside the heading can centre on it.
fn heading_line(window: &Window, cx: &App) -> Pixels {
    let size = cx.theme().text(Text::Title);
    window.pixel_snap(
        window
            .text_style()
            .line_height
            .to_pixels(size.into(), window.rem_size()),
    )
}

/// How far below the middle of a title's capitals the middle of its lowercase letters sits. A
/// glyph centred on the title's line moves down by this much to sit on the lowercase, which is
/// what the eye reads as the middle of a mostly lowercase title.
fn lowercase_drop(window: &Window, cx: &App) -> Pixels {
    let size = cx.theme().text(Text::Title);
    let text = window.text_system();
    let font = text.resolve_font(&window.text_style().font());
    window.pixel_snap((text.cap_height(font, size) - text.x_height(font, size)) / 2.)
}

/// How far a heading's count rises from the bottom of the title's line to stand on the title's
/// baseline. gpui lines text up by its line box and knows no baseline, and the baseline of the
/// count's smaller text lies nearer the bottom of its box than the title's does. Each line and
/// baseline is put on the pixel grid before the two are compared, as gpui draws them, so the
/// digits land on the very row the title's letters stand on.
fn count_lift(window: &Window, cx: &App) -> Pixels {
    let theme = cx.theme();
    let style = window.text_style();
    let text = window.text_system();
    let font = text.resolve_font(&style.font());
    let below = |size: Pixels| {
        let line = window.pixel_snap(style.line_height.to_pixels(size.into(), window.rem_size()));
        // a font's descent reads as a negative height, and a line stands its text in the middle
        // of what its ascent and descent leave of it
        let (ascent, descent) = (text.ascent(font, size), text.descent(font, size).abs());
        line - window.pixel_snap((line - ascent - descent) / 2. + ascent)
    };
    below(theme.text(Text::Title)) - below(theme.text(Text::Large))
}

/// How tall the heading of a shelf stands, which one above something else takes too, so that all the
/// headings of a page keep the same room.
pub(crate) fn head(window: &Window, cx: &App) -> Pixels {
    let theme = *cx.theme();

    snapped(theme.text(Text::Title) * LEADING, window).max(theme.metrics.control_small)
}

/// The gap between a rail's cards that makes `columns` of them, each `card` wide, span `width`
/// exactly. A rail of one column keeps the usual gap to the card after it.
fn row_gap(width: Pixels, card: Pixels, columns: usize) -> Pixels {
    match columns > 1 {
        true => (width - card * columns as f32) / (columns - 1) as f32,
        false => RAIL_GAP,
    }
}

/// Draws the card at a place in a rail once it scrolls into view, or nothing once what it
/// stood for is gone.
type DrawCard = Box<dyn Fn(usize, &mut Window, &mut App) -> Option<Card>>;
/// Draws the slot at a place in a strip once it scrolls into view.
type DrawSlot = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
/// Turns a deck to the page it is given, counted from 0.
type TurnPage = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The page dots of a deck and the two arrows after them, which stand at the same place however
/// many dots there are. A deck of one page draws none of it.
#[derive(IntoElement)]
pub(crate) struct Pager {
    id: SharedString,
    /// What screen readers hear the pages belong to.
    name: SharedString,
    pages: usize,
    at: f32,
    previous: Option<usize>,
    next: Option<usize>,
    on_page: TurnPage,
}

/// Where the pages of a rail lie: one full row apart, but for the last, which ends where the
/// rail does and so stands less than a row after the one before when it is not full.
#[derive(Clone, Copy, Debug)]
struct Pages {
    count: usize,
    row: Pixels,
    /// How far the rail scrolls in all.
    reach: Pixels,
}

/// The slots a strip lays side by side.
#[derive(Clone, Copy)]
pub(crate) struct Slots {
    /// How wide a slot stands, and how many fit across the content.
    pub(crate) wide: Pixels,
    pub(crate) across: usize,
    pub(crate) tall: Pixels,
    /// How far a slot reaches past its column on either side, for rows whose hover fill does
    /// while the covers in them line up with the heading.
    pub(crate) bleed: Pixels,
}

/// One sideways run of equally wide slots: its title with a pager centred on it, over a sideways
/// scroller whose slots spread so a full page spans the content exactly and an arrow press moves
/// one page. The scroller reaches past the content by the page inset on either side and fades
/// its slots out across that inset, so at rest the fades lie over empty room. Every rail of
/// cards and every deck of rows that scrolls sideways draws with it. A strip given no items
/// stands in for them with placeholders while they are on their way.
#[derive(IntoElement)]
pub(crate) struct Strip {
    tag: &'static str,
    place: usize,
    title: SharedString,
    /// The width of the content the slots span.
    width: Pixels,
    slots: Slots,
    /// The number of slots, none while they are on their way, and what draws each.
    count: Option<usize>,
    draw: DrawSlot,
    /// A hash of what the strip shows, so it starts over at its first slot for something else.
    subject: u64,
    more: Option<Destination>,
    action: Option<Button>,
    aimed: Option<usize>,
}

/// One horizontal card rail, which Home and genre shelves, the results of a search and the
/// recommendations of artist and album pages all draw with. The rail sizes each card as a flat
/// tile and gives it its place in the set. A rail given no cards stands in for them with skeleton
/// tiles while they are on their way.
#[derive(IntoElement)]
pub(crate) struct CardRail {
    tag: &'static str,
    place: usize,
    title: SharedString,
    /// The width of the content the cards span, which decides how wide each stands and how many
    /// fit across.
    width: Pixels,
    cards: Option<(usize, DrawCard)>,
    /// A hash of what the rail recommends from, so it starts over at its first card for
    /// another one.
    subject: u64,
    kind: Tiles,
    /// The page the rail is the first row of, which its title opens.
    more: Option<Destination>,
    /// The card the keyboard stands on, which the rail keeps in view.
    aimed: Option<usize>,
}

/// What the tiles of a shelf are, which decides how wide and how tall they stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tiles {
    Covers,
    /// Featured picks, which stand larger and wear an eyebrow.
    Featured,
    /// Genres on grounds of their own.
    Plates,
    /// Artists, smaller than covers and with their names centred under them.
    Faces,
}

/// A section title with an optional pager centred on its line.
#[derive(IntoElement)]
pub(crate) struct PagedHead {
    tag: &'static str,
    place: Option<usize>,
    title: SharedString,
    base: Div,
    action: Option<Button>,
    pager: Option<Pager>,
    /// The page the section is the first row of. With one, the title and a chevron after it
    /// are the link that opens it.
    more: Option<Destination>,
    /// How many things the section is about, set quietly after the title.
    count: Option<SharedString>,
}

impl Tiles {
    /// What the shelf `section` holds. One of nothing but genres is a shelf of plates.
    fn of(section: &GenreSection) -> Self {
        let genre = |item: &GenreItem| matches!(item, GenreItem::Genre(_));
        match !section.items.is_empty() && section.items.iter().all(genre) {
            true => Self::Plates,
            false => Self::Covers,
        }
    }

    /// How the tiles fill rows of `width`.
    fn layout(self, width: Pixels, window: &Window, cx: &App) -> CardLayout {
        match self {
            Self::Covers | Self::Featured => CardGrid::layout(width, window, cx),
            Self::Plates => CardGrid::plates(width, window, cx),
            Self::Faces => CardGrid::faces(width, window, cx),
        }
    }

    /// How tall a tile `wide` stands.
    fn tall(self, wide: Pixels, window: &Window, cx: &App) -> Pixels {
        match self {
            Self::Covers | Self::Faces => Card::tile_height(wide, window, cx),
            Self::Featured => {
                Card::tile_height(wide, window, cx) + Card::eyebrow_height(window, cx)
            }
            Self::Plates => Card::plate_height(wide),
        }
    }

    /// The slots of a rail of these tiles across `width`. Featured picks stand two thirds as many
    /// across as covers.
    fn slots(self, width: Pixels, window: &Window, cx: &App) -> Slots {
        let layout = self.layout(width, window, cx);
        let (wide, across) = match self {
            Self::Featured => {
                let across = (layout.columns * 2 / 3).max(1);
                let wide = (width - RAIL_GAP * (across - 1) as f32) / across as f32;
                (wide, across)
            }
            _ => (layout.card, layout.columns),
        };
        Slots {
            wide,
            across,
            tall: self.tall(wide, window, cx),
            bleed: Pixels::ZERO,
        }
    }
}

impl Strip {
    /// A strip under `title`, unique on its page by `tag` and `place`, across content `width`
    /// wide. It fills its parent, which reaches past the content by the page inset on either
    /// side. `draw` builds a slot, or the placeholder of one until the strip is given its items.
    pub(crate) fn new(
        tag: &'static str,
        place: usize,
        title: SharedString,
        width: Pixels,
        slots: Slots,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            tag,
            place,
            title,
            width,
            slots,
            count: None,
            draw: Box::new(draw),
            subject: 0,
            more: None,
            action: None,
            aimed: None,
        }
    }

    /// Fills the strip with `count` slots.
    pub(crate) fn items(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    /// Starts the strip over at its first slot when `subject` changes, a hash of what it shows.
    pub(crate) fn subject(mut self, subject: u64) -> Self {
        self.subject = subject;
        self
    }

    /// Makes the title the link to `more`, the page the strip is the first row of.
    pub(crate) fn more(mut self, more: Option<Destination>) -> Self {
        self.more = more;
        self
    }

    /// Places a button at the right of the title, before the pager.
    pub(crate) fn action(mut self, action: Option<Button>) -> Self {
        self.action = action;
        self
    }

    /// Turns to the page the slot `aimed` stands on whenever the keyboard moves to another one
    /// that is not in view.
    pub(crate) fn aimed(mut self, aimed: Option<usize>) -> Self {
        self.aimed = aimed;
        self
    }

    /// How far below the top of a strip its slots start.
    pub(crate) fn lead(window: &Window, cx: &App) -> Pixels {
        head(window, cx) + HEADING_GAP
    }
}

impl RenderOnce for Strip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            tag,
            place,
            title,
            width,
            slots,
            count,
            draw,
            subject,
            more,
            action,
            aimed,
        } = self;
        let Slots {
            wide,
            across,
            tall,
            bleed,
        } = slots;
        let inset = cx.theme().metrics.inset;
        let side = inset - bleed;
        let span = width + bleed * 2.;
        // The gap spreads the room the slots leave exactly, unlike the grid's whole-pixel gap,
        // so a full row ends on the content's right edge and an arrow press moves one row.
        let gap = row_gap(span, wide, across);
        let strip = div().flex().flex_col().gap_3();
        let head = PagedHead::new(tag, title.clone())
            .place(place)
            .more(more)
            .action(action)
            .px(inset)
            .h(head(window, cx));
        let Some(count) = count else {
            let slots: Vec<AnyElement> = (0..=across).map(|slot| draw(slot, window, cx)).collect();
            let pending = div()
                .flex()
                .w_full()
                .h(tall)
                .px(side)
                .gap(gap)
                .overflow_hidden()
                .children(
                    slots
                        .into_iter()
                        .map(|slot| div().flex_none().w(wide).child(slot)),
                );
            return strip.child(head).child(pending).into_any_element();
        };

        let page = window.current_view();
        let key = ElementId::NamedInteger(RAIL_STATE, keyed(tag, place, subject));
        let scroll = RailScroll::open(key.clone(), window, cx);
        let pages = Pages {
            count: count.div_ceil(across),
            row: (wide + gap) * across as f32,
            reach: ((wide + gap) * count as f32 - gap - span).max(Pixels::ZERO),
        };
        let presentation = scroll.presentation();
        let last = window.use_keyed_state((key, "aimed"), cx, |_, _| None);
        if *last.read(cx) != aimed {
            last.update(cx, |last, _| *last = aimed);
            if let Some(aimed) = aimed {
                let (from, goal) = ((wide + gap) * aimed as f32, -scroll.goal());
                if from < goal - STEADY || from + wide > goal + span + STEADY {
                    scroll.glide_to(pages.start(aimed / across), window);
                }
            }
        }
        let head = head.when(count > across, |head| {
            let goal = -scroll.goal();
            let turned = scroll.clone();
            head.pager(
                Pager::new(
                    part(tag, "pages", Some(place)),
                    title,
                    pages.count,
                    move |to, window, cx| {
                        turned.glide_to(pages.start(to), window);
                        cx.notify(page);
                    },
                )
                .at(pages.at(scroll.shown()))
                .steps(pages.before(goal), pages.after(goal)),
            )
        });

        strip
            .child(head)
            .child(
                div().w_full().fade_sides(side, side).child(Hold::new(
                    (tag, place),
                    Axis::Horizontal,
                    scroll.handle(),
                    scroll
                        .surface(div(), (tag, place), Pixels::ZERO)
                        .when(presentation.x != Pixels::ZERO, |this| {
                            this.layer_translate(presentation)
                        })
                        .w_full()
                        .px(side)
                        .h(tall)
                        .child(
                            Deck::new(part(tag, "rail", Some(place)))
                                .across()
                                .hold()
                                .rows(std::iter::repeat_n(wide, count))
                                .gap(gap)
                                .replayed()
                                .draw(draw),
                        ),
                )),
            )
            .into_any_element()
    }
}

impl CardRail {
    /// A rail under `title`, unique on its page by `tag` and `place`, laid out across content
    /// `width` wide. It fills its parent, which reaches past the content by the page inset on
    /// either side.
    pub(crate) fn new(tag: &'static str, place: usize, title: SharedString, width: Pixels) -> Self {
        Self {
            tag,
            place,
            title,
            width,
            cards: None,
            subject: 0,
            kind: Tiles::Covers,
            more: None,
            aimed: None,
        }
    }

    /// Names what the rail recommends from, such as the album whose page it stands on. The
    /// rail starts over at its first card when the page shows another one.
    pub(crate) fn subject(mut self, subject: impl Hash) -> Self {
        self.subject = hashed(subject);
        self
    }

    /// Makes the rail's title the link to `more`, the page the rail is the first row of.
    pub(crate) fn more(mut self, more: Option<Destination>) -> Self {
        self.more = more;
        self
    }

    /// Makes the rail one of featured picks: two thirds as many cards across as a shelf shows,
    /// so each stands larger, with room for the eyebrow each wears over its title.
    pub(crate) fn featured(mut self) -> Self {
        self.kind = Tiles::Featured;
        self
    }

    /// Makes the rail one of artists alone, whose round pictures stand smaller than covers.
    pub(crate) fn faces(mut self) -> Self {
        self.kind = Tiles::Faces;
        self
    }

    /// Keeps the card `aimed`, which the keyboard stands on, in view.
    pub(crate) fn aimed(mut self, aimed: Option<usize>) -> Self {
        self.aimed = aimed;
        self
    }

    /// Fills the rail with `count` cards, each drawn by `draw` once it scrolls into view.
    pub(crate) fn cards(
        mut self,
        count: usize,
        draw: impl Fn(usize, &mut Window, &mut App) -> Option<Card> + 'static,
    ) -> Self {
        self.cards = Some((count, Box::new(draw)));
        self
    }
}

impl RenderOnce for CardRail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            tag,
            place,
            title,
            width,
            cards,
            subject,
            kind,
            more,
            aimed,
        } = self;
        let slots = kind.slots(width, window, cx);
        let wide = slots.wide;
        let strip = match cards {
            None => Strip::new(tag, place, title, width, slots, move |slot, _, _| {
                Card::skeleton(("rail-pending", slot))
                    .when(kind == Tiles::Faces, Card::circle)
                    .tile(wide)
                    .into_any_element()
            }),
            Some((count, draw)) => Strip::new(
                tag,
                place,
                title,
                width,
                slots,
                move |slot, window, cx| match draw(slot, window, cx) {
                    Some(card) => card
                        .tile(wide)
                        .flat()
                        .when(kind == Tiles::Faces, Card::centered)
                        .aria_position_in_set(slot + 1)
                        .aria_size_of_set(count)
                        .into_any_element(),
                    None => div().into_any_element(),
                },
            )
            .items(count),
        };
        strip.subject(subject).more(more).aimed(aimed)
    }
}

impl PagedHead {
    pub(crate) fn new(tag: &'static str, title: impl Into<SharedString>) -> Self {
        Self {
            tag,
            place: None,
            title: title.into(),
            base: div(),
            action: None,
            pager: None,
            more: None,
            count: None,
        }
    }

    /// Places a section action at the right, before any pager.
    pub(crate) fn action(mut self, action: Option<Button>) -> Self {
        self.action = action;
        self
    }

    /// Sets `count` after the title, quieter than it: how many things the section is about
    /// when it shows only some of them. It is drawn only, so whoever sets it says the count to
    /// screen readers on the section itself.
    pub(crate) fn count(mut self, count: Option<SharedString>) -> Self {
        self.count = count;
        self
    }

    /// Suffixes the heading's element ids with `place` so stacked shelves stay distinct.
    pub(crate) fn place(mut self, place: usize) -> Self {
        self.place = Some(place);
        self
    }

    /// Makes the title the link to `more`, the page the section is the first row of.
    pub(crate) fn more(mut self, more: Option<Destination>) -> Self {
        self.more = more;
        self
    }

    /// Shows the pages of what the section holds at the right, on the title's line.
    pub(crate) fn pager(mut self, pager: Pager) -> Self {
        self.pager = Some(pager);
        self
    }
}

impl Styled for PagedHead {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for PagedHead {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            tag,
            place,
            title,
            mut base,
            action,
            pager,
            more,
            count,
        } = self;
        let overrides = std::mem::take(base.style());
        let theme = *cx.theme();
        let heading = Label::new(title.clone())
            .title()
            .heading(part(tag, "heading", place), 2);
        let heading = match count {
            None => heading.into_any_element(),
            Some(count) => div()
                .flex()
                .items_end()
                .gap_2()
                .min_w_0()
                .child(heading)
                .child(
                    div()
                        .flex_none()
                        .relative()
                        .bottom(count_lift(window, cx))
                        .text_size(theme.text(Text::Large))
                        .text_color(theme.muted_foreground)
                        .font_features(tabular())
                        .child(count),
                )
                .into_any_element(),
        };
        let heading = match more {
            None => heading,
            Some(more) => div()
                .id(part(tag, "more", place))
                .group(MORE)
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .link(more)
                .aria_label(t!("common-open-named", name = title.as_ref()))
                .child(heading)
                .child(
                    svg()
                        .path(icons::path("icons/chevron-right.svg"))
                        .size(theme.text(Text::Large))
                        .flex_none()
                        .relative()
                        .top(lowercase_drop(window, cx))
                        .text_color(theme.muted_foreground)
                        .group_hover(MORE, move |style| style.text_color(theme.foreground)),
                )
                .into_any_element(),
        };
        let mut head = base
            .flex()
            .items_end()
            .justify_between()
            .gap_4()
            .child(heading)
            .when_some(action, |head, action| {
                head.child(action.ml_auto().flex_shrink(1.).min_w_0().self_center())
            })
            .when_some(pager, |head, pager| {
                head.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(heading_line(window, cx))
                        .child(pager),
                )
            });
        head.style().refine(&overrides);
        head
    }
}

impl Pager {
    /// A pager over `pages` pages of what `name` titles, standing on the first until told where
    /// it stands. `on_page` turns the deck.
    pub(crate) fn new(
        id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        pages: usize,
        on_page: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            pages,
            at: 0.,
            previous: None,
            next: None,
            on_page: Rc::new(on_page),
        }
    }

    /// Stands `at` pages in, by fractions of a page as the deck moves between two.
    fn at(mut self, at: f32) -> Self {
        self.at = at;
        self
    }

    /// Where the previous and the next arrow go, an arrow with nowhere to go drawn spent.
    fn steps(mut self, previous: Option<usize>, next: Option<usize>) -> Self {
        self.previous = previous;
        self.next = next;
        self
    }

    /// One of the two round arrows, which turns to the page `to`.
    fn arrow(&self, forward: bool, to: Option<usize>) -> Button {
        let turn = self.on_page.clone();
        let (kind, icon, tooltip) = match forward {
            true => ("next", "icons/chevron-right.svg", "common-next"),
            false => ("previous", "icons/chevron-left.svg", "common-previous"),
        };
        Button::new(SharedString::from(format!("{}-{kind}", self.id)))
            .small()
            .secondary()
            .icon(icon)
            .tooltip(tooltip)
            .disabled(to.is_none())
            .when_some(to, |button, to| {
                button.on_click(move |_, window, cx| turn(to, window, cx))
            })
    }
}

impl RenderOnce for Pager {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let gap = cx.theme().metrics.pad;
        let row = div().flex().flex_none().items_center();
        if self.pages < 2 {
            return row;
        }
        let turn = self.on_page.clone();
        let dots = PageDots::new(self.id.clone(), self.pages, self.at)
            .name(t!("page-dots-of", name = self.name.as_ref()))
            .on_pick(move |page, window, cx| turn(page, window, cx));

        row.child(dots.mr(gap * 1.5))
            .child(self.arrow(false, self.previous).mr(gap * 0.75))
            .child(self.arrow(true, self.next))
    }
}

impl Pages {
    /// How far the rail scrolls to stand on `page`.
    fn start(&self, page: usize) -> Pixels {
        (self.row * page as f32).min(self.reach)
    }

    /// Which page the rail shows once scrolled by `offset`, by fractions of the way between two.
    fn at(&self, offset: Pixels) -> f32 {
        let last = self.count.saturating_sub(1);
        if last == 0 || offset >= self.reach {
            return last as f32;
        }
        let page = ((offset.max(Pixels::ZERO) / self.row) as usize).min(last - 1);
        let (from, to) = (self.start(page), self.start(page + 1));
        page as f32 + ((offset - from) / (to - from)).clamp(0., 1.)
    }

    /// The last page that starts before `offset`, `None` at the start of the rail.
    fn before(&self, offset: Pixels) -> Option<usize> {
        (0..self.count)
            .rev()
            .find(|page| self.start(*page) < offset - STEADY)
    }

    /// The first page that starts after `offset`, `None` at the end of the rail.
    fn after(&self, offset: Pixels) -> Option<usize> {
        (0..self.count).find(|page| self.start(*page) > offset + STEADY)
    }
}

fn part(tag: &str, kind: &str, place: Option<usize>) -> SharedString {
    match place {
        Some(place) => SharedString::from(format!("{tag}-{kind}-{place}")),
        None => SharedString::from(format!("{tag}-{kind}")),
    }
}

/// A row of skeleton tiles standing in for a rail's cards, spaced the way the cards will be.
fn skeletons<I: Into<ElementId>>(
    width: Pixels,
    card: Pixels,
    columns: usize,
    inset: Pixels,
    id: impl Fn(usize) -> I,
) -> Div {
    div()
        .flex()
        .px(inset)
        .gap(row_gap(width, card, columns))
        .overflow_hidden()
        .children((0..=columns).map(|place| Card::skeleton(id(place)).tile(card)))
}

/// The key of a rail's scroll state, which changes with the rail's subject.
fn keyed(tag: &str, place: usize, subject: u64) -> u64 {
    hashed((tag, place, subject))
}

/// A number that stands for what a strip shows, see [`Strip::subject`].
pub(crate) fn hashed(subject: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    subject.hash(&mut hasher);
    hasher.finish()
}

/// The page a shelf's heading opens. A shelf of what was played lately opens the history, whether
/// Sonora made it or the provider did.
fn destination(section: &GenreSection) -> Option<Destination> {
    if played(&section.title) {
        return Some(Destination::History);
    }
    section.more.as_ref().map(|link| match link {
        SectionLink::Releases => Destination::Releases,
        SectionLink::Picks => Destination::Picks,
        SectionLink::Shelf(id) => Destination::Shelf(SharedString::from(id.clone())),
    })
}

/// Whether a shelf under `title` shows what was played lately. Providers title theirs in English.
fn played(title: &str) -> bool {
    title == PLAYED_TITLE || title.trim().eq_ignore_ascii_case("recently played")
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::Pages;

    /// Three pages of a row each 600 wide, the last holding only half a row.
    const RAIL: Pages = Pages {
        count: 3,
        row: px(600.),
        reach: px(900.),
    };

    #[test]
    fn the_end_of_the_rail_is_its_last_page_though_not_full() {
        assert_eq!(RAIL.at(px(0.)), 0.);
        assert_eq!(RAIL.at(px(300.)), 0.5);
        assert_eq!(RAIL.at(px(600.)), 1.);
        assert_eq!(RAIL.at(px(750.)), 1.5);
        assert_eq!(RAIL.at(px(900.)), 2.);
        assert_eq!(RAIL.start(2), px(900.));
    }

    #[test]
    fn a_rail_past_either_end_stands_on_the_page_there() {
        assert_eq!(RAIL.at(px(-40.)), 0.);
        assert_eq!(RAIL.at(px(940.)), 2.);
    }

    #[test]
    fn the_arrows_go_to_the_nearest_page_on_either_side() {
        assert_eq!(RAIL.before(px(0.)), None);
        assert_eq!(RAIL.after(px(0.)), Some(1));
        assert_eq!(RAIL.before(px(700.)), Some(1));
        assert_eq!(RAIL.after(px(700.)), Some(2));
        assert_eq!(RAIL.before(px(900.)), Some(1));
        assert_eq!(RAIL.after(px(900.)), None);
    }

    #[test]
    fn a_rail_resting_short_of_its_end_by_rounding_has_no_next_page() {
        assert_eq!(RAIL.after(px(899.)), None);
        assert_eq!(RAIL.before(px(899.)), Some(1));
    }
}
