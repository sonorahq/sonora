use gpui::prelude::*;
use gpui::{
    AnyElement, App, Axis, ClickEvent, Context, Div, ElementId, Entity, Pixels, SharedString,
    StyleRefinement, WeakEntity, Window, div, linear_color_stop, linear_gradient, px, svg,
};
use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::rc::Rc;

use i18n::t;
use logic::home::PLAYED_TITLE;
use music::{GenreItem, GenreSection, SectionLink};
use router::{Destination, Link as _};
use state::Playback;
use ui::{
    ActiveTheme as _, Button, Card, Deck, Hold, Label, Mode, RailScroll, Skeleton, Text, snapped,
    tabular,
};

use crate::shared::album_grid::CardGrid;
use crate::shared::cards;

const PLATE: Pixels = px(260.);
const LANES: usize = 5;
const ROWS: usize = 3;
const STEADY: Pixels = px(0.5);
const PENDING: usize = 3;
const RAIL_GAP: Pixels = px(16.);
const STACK_GAP: Pixels = px(32.);
const LANE_GAP: Pixels = px(8.);
const HEADING_GAP: Pixels = px(12.);
const LEADING: f32 = 1.4;
const HEADING: Pixels = px(140.);
const RAIL_STATE: SharedString = SharedString::new_static("rail-state");
/// The hover group of a shelf heading that opens a page, which lights its chevron.
const MORE: &str = "shelf-more";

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
                            .rounded(theme.radius),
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
                let layout = CardGrid::layout(width, window, cx);
                let rows = match self.whole {
                    true => section.items.len().div_ceil(layout.columns).max(1),
                    false => 1,
                };
                Card::tile_height(layout.card, window, cx) * rows as f32
                    + RAIL_GAP * (rows - 1) as f32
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
                self.card(place * 100 + index, item, cx)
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
        let layout = CardGrid::layout(width, window, cx);
        let total = section.items.len();
        let rows = section
            .items
            .chunks(layout.columns)
            .enumerate()
            .map(|(row, items)| {
                CardGrid::new(layout).children(items.iter().enumerate().map(|(column, item)| {
                    let index = row * layout.columns + column;
                    self.card(place * 100 + index, item, cx)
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

        CardRail::new(self.id, place, i18n::translate(&section.title), width)
            .subject(self.generation)
            .more(destination(section))
            .cards(section.items.len(), move |index, _, cx| {
                let view = drawn.upgrade()?;
                let item = feed.get(place)?.items.get(index)?;
                Some(view.read(cx).card(place * 100 + index, item, cx))
            })
            .into_any_element()
    }

    fn card(&self, id: usize, item: &GenreItem, cx: &App) -> Card {
        cards::item_card(slot("item", id), item, &self.playback, cx)
    }
}

pub(crate) fn plate(
    id: impl Into<ElementId>,
    genre: &music::Genre,
    tile: Option<Pixels>,
    cx: &App,
) -> Card {
    cards::genre_card(id, genre).map(|card| dressed(card, tile, cx))
}

pub(crate) fn grid(
    id: &'static str,
    genres: Rc<Vec<music::Genre>>,
    width: Pixels,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let lanes = lanes(width);
    let row = snapped(cx.theme().metrics.list_row, window);
    let rows = genres.len().div_ceil(lanes);

    Deck::new(id)
        .hold_items((0..rows).map(|row| row * lanes))
        .rows((0..rows).map(|_| row))
        .gap(LANE_GAP)
        .draw(move |place, _, cx| {
            let first = place * lanes;
            let cells = (first..(first + lanes).min(genres.len())).map(|index| {
                plate((id, index), &genres[index], None, cx)
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(genres.len())
            });

            div()
                .flex()
                .w_full()
                .gap_2()
                .children(cells.map(|cell| div().flex().flex_col().flex_1().min_w_0().child(cell)))
                .into_any_element()
        })
        .into_any_element()
}

/// Category tiles keep their height as the grid changes columns.
pub(crate) fn category_height(cx: &App) -> Pixels {
    let metrics = cx.theme().metrics;
    metrics.row + metrics.pad * 4.
}

/// Displays the ordered cards of a Browse shelf or directory in a responsive grid.
pub(crate) fn categories(id: &str, genres: &[music::Genre], width: Pixels, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    let gap = theme.metrics.pad;
    let columns = lanes(width);
    let tile = (width - gap * columns.saturating_sub(1) as f32) / columns as f32;
    let mut covers = std::collections::HashMap::new();
    for cover in genres.iter().filter_map(|genre| genre.cover.as_deref()) {
        *covers.entry(cover).or_insert(0) += 1;
    }
    div()
        .flex()
        .flex_col()
        .gap(gap)
        .children(
            genres
                .chunks(columns)
                .enumerate()
                .map(|(row, genres_in_row)| {
                    div()
                        .flex()
                        .gap(gap)
                        .children(genres_in_row.iter().enumerate().map(|(column, genre)| {
                            let mut tint = theme.primary;
                            // Spread tints around the theme's accent while keeping titles on the neutral side.
                            let index = row * columns + column;
                            tint.h = (tint.h + (index % 5) as f32 * 0.13).fract();
                            let tint = theme.accent(tint);
                            let cover = genre.cover.clone().filter(|url| covers[url.as_str()] == 1);

                            cards::genre_card(
                                SharedString::from(format!("{id}-category-{}", genre.id)),
                                genre,
                            )
                            .cover(cover)
                            .accent()
                            .hint()
                            .aria_position_in_set(index + 1)
                            .aria_size_of_set(genres.len())
                            .art(theme.metrics.row)
                            .art_radius(theme.radius.min(gap))
                            .size(Text::Heading)
                            .h(category_height(cx))
                            .w(tile)
                            .min_w_0()
                            .flex_none()
                            .px(gap * 1.5)
                            .border_1()
                            .border_color(theme.border)
                            .bg(linear_gradient(
                                115.,
                                linear_color_stop(theme.secondary.blend(tint.opacity(0.46)), 0.),
                                linear_color_stop(theme.secondary, 0.75),
                            ))
                            .hover(|style| style.border_color(tint))
                        }))
                }),
        )
        .into_any_element()
}

/// How many columns a grid of genre plates `width` wide lays out.
pub(crate) fn lanes(width: Pixels) -> usize {
    ((width / PLATE).floor().max(1.) as usize).min(LANES)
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

fn head(window: &Window, cx: &App) -> Pixels {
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

fn dressed(card: Card, tile: Option<Pixels>, cx: &App) -> Card {
    match tile {
        Some(width) => card.tile(width).flat(),
        None => card.bg(cx.theme().secondary),
    }
}

/// Draws the card at a place in a rail once it scrolls into view, or nothing once what it
/// stood for is gone.
type DrawCard = Box<dyn Fn(usize, &mut Window, &mut App) -> Option<Card>>;
pub(crate) type PagingClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One horizontal card rail: its title with paging arrows centred on it, over a sideways
/// scroller whose cards spread so a full row spans the content exactly and an arrow press moves
/// one row. The scroller reaches past the content by the page inset on either side and fades its
/// cards out across that inset, so at rest the fades lie over empty room. Home and genre shelves
/// and the recommendations of artist and album pages all draw with it. The rail sizes each card
/// as a flat tile and gives it its place in the set. A rail given no cards stands in for them
/// with skeleton tiles while they are on their way.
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
    /// Whether the rail holds featured picks, which stand larger and wear an eyebrow.
    featured: bool,
    /// The page the rail is the first row of, which its title opens.
    more: Option<Destination>,
}

/// A section title with optional previous and next paging arrows centred on its line.
#[derive(IntoElement)]
pub(crate) struct PagedHead {
    tag: &'static str,
    place: Option<usize>,
    title: SharedString,
    base: Div,
    action: Option<Button>,
    arrows: Option<[(bool, Option<PagingClick>); 2]>,
    /// The page the section is the first row of. With one, the title and a chevron after it
    /// are the link that opens it.
    more: Option<Destination>,
    /// How many things the section is about, set quietly after the title.
    count: Option<SharedString>,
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
            featured: false,
            more: None,
        }
    }

    /// Names what the rail recommends from, such as the album whose page it stands on. The
    /// rail starts over at its first card when the page shows another one.
    pub(crate) fn subject(mut self, subject: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        subject.hash(&mut hasher);
        self.subject = hasher.finish();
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
        self.featured = true;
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
            featured,
            more,
        } = self;
        let layout = CardGrid::layout(width, window, cx);
        let (card, columns) = match featured {
            true => {
                let columns = (layout.columns * 2 / 3).max(1);
                let card = (width - RAIL_GAP * (columns - 1) as f32) / columns as f32;
                (card, columns)
            }
            false => (layout.card, layout.columns),
        };
        let tall = Card::tile_height(card, window, cx)
            + match featured {
                true => Card::eyebrow_height(window, cx),
                false => Pixels::ZERO,
            };
        let inset = cx.theme().metrics.inset;
        let rail = div().flex().flex_col().gap_3();
        let head = PagedHead::new(tag, title)
            .place(place)
            .more(more)
            .px(inset)
            .h(head(window, cx));
        let Some((count, draw)) = cards else {
            let pending = skeletons(width, card, columns, inset, |place| ("rail-pending", place));
            return rail
                .child(head)
                .child(pending.w_full().h(tall))
                .into_any_element();
        };

        let page = window.current_view();
        let key = ElementId::NamedInteger(RAIL_STATE, keyed(tag, place, subject));
        let scroll = RailScroll::open(key, window, cx);
        // The gap spreads the room the cards leave exactly, unlike the grid's whole-pixel gap,
        // so a full row ends on the content's right edge and an arrow press moves one row.
        let gap = row_gap(width, card, columns);
        let row = (card + gap) * columns as f32;
        let step = |forward: bool| -> PagingClick {
            let scroll = scroll.clone();
            Box::new(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                scroll.slide(forward, row, window);
                cx.notify(page);
            })
        };
        let head = head.when(count > columns, |head| {
            let at = scroll.goal();
            let reach = scroll.handle().max_offset().x;
            head.arrows(
                (at >= -STEADY, Some(step(false))),
                (
                    reach > Pixels::ZERO && at <= STEADY - reach,
                    Some(step(true)),
                ),
            )
        });

        rail.child(head)
            .child(Hold::new(
                (tag, place),
                Axis::Horizontal,
                scroll.handle(),
                scroll
                    .surface(div(), (tag, place), inset)
                    .w_full()
                    .px(inset)
                    .h(tall)
                    .child(
                        Deck::new(part(tag, "rail", Some(place)))
                            .across()
                            .hold()
                            .rows(std::iter::repeat_n(card, count))
                            .gap(gap)
                            .draw(move |index, window, cx| match draw(index, window, cx) {
                                Some(drawn) => drawn
                                    .tile(card)
                                    .flat()
                                    .aria_position_in_set(index + 1)
                                    .aria_size_of_set(count)
                                    .into_any_element(),
                                None => div().into_any_element(),
                            }),
                    ),
            ))
            .into_any_element()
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
            arrows: None,
            more: None,
            count: None,
        }
    }

    /// Places a section action at the right, alongside any paging arrows.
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

    /// Suffixes the heading and arrow element ids with `place` so stacked shelves stay distinct.
    pub(crate) fn place(mut self, place: usize) -> Self {
        self.place = Some(place);
        self
    }

    /// Makes the title the link to `more`, the page the section is the first row of.
    pub(crate) fn more(mut self, more: Option<Destination>) -> Self {
        self.more = more;
        self
    }

    /// Shows the previous and next paging arrows, each with its disabled flag and click handler.
    pub(crate) fn arrows(
        mut self,
        previous: (bool, Option<PagingClick>),
        next: (bool, Option<PagingClick>),
    ) -> Self {
        self.arrows = Some([previous, next]);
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
            arrows,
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
            .when_some(arrows, |head, [back, forward]| {
                head.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .h(heading_line(window, cx))
                        .child(arrow(part(tag, "previous", place), false, back))
                        .child(arrow(part(tag, "next", place), true, forward)),
                )
            });
        head.style().refine(&overrides);
        head
    }
}

fn arrow(
    id: SharedString,
    forward: bool,
    (disabled, on_click): (bool, Option<PagingClick>),
) -> Button {
    Button::new(id)
        .small()
        .outline()
        .icon(match forward {
            true => "icons/chevron-right.svg",
            false => "icons/chevron-left.svg",
        })
        .tooltip(match forward {
            true => "common-next",
            false => "common-previous",
        })
        .disabled(disabled)
        .when_some(on_click, Button::on_click)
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
    let mut hasher = DefaultHasher::new();
    (tag, place, subject).hash(&mut hasher);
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

fn slot(kind: &'static str, place: usize) -> ElementId {
    ElementId::NamedInteger(SharedString::new_static(kind), place as u64)
}
