use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Axis, Context, Div, ElementId, Entity, EntityId, Pixels, ScrollEvent,
    ScrollHandle, SharedString, Stateful, WeakEntity, Window, div, linear_color_stop,
    linear_gradient, point, px,
};
use std::rc::Rc;

use music::{Genre, GenreItem, GenreSection};
use state::{Origin, Playback};
use ui::{
    ActiveTheme as _, Button, Card, Deck, Glide, Hold, Mode, Skeleton, Text, heading, snapped,
};

use crate::shared::album_grid::{CardGrid, CardLayout};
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

/// A See all directory: a page whose sections hold only subcategories, with the cover each
/// tile shows. A cover two tiles share stands for neither, so it is left off both. It is worked
/// out once per load rather than on every frame.
pub(crate) struct Directory {
    genres: Vec<Genre>,
    covers: Vec<Option<String>>,
}

pub(crate) struct Shelves {
    id: &'static str,
    host: EntityId,
    playback: Entity<Playback>,
    rails: Vec<(ScrollHandle, Glide)>,
}

impl Directory {
    /// The directory `sections` make, or `None` when they hold anything but genres.
    pub(crate) fn of(sections: &[GenreSection]) -> Option<Self> {
        if sections.is_empty() {
            return None;
        }
        let genres: Vec<Genre> = sections
            .iter()
            .flat_map(|section| &section.items)
            .map(|item| match item {
                GenreItem::Genre(genre) => Some(genre.clone()),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let mut shared = std::collections::HashMap::new();
        for cover in genres.iter().filter_map(|genre| genre.cover.as_deref()) {
            *shared.entry(cover).or_insert(0) += 1;
        }
        let covers = genres
            .iter()
            .map(|genre| {
                genre
                    .cover
                    .clone()
                    .filter(|cover| shared[cover.as_str()] == 1)
            })
            .collect();

        Some(Self { genres, covers })
    }
}

impl Shelves {
    pub(crate) fn new(id: &'static str, host: EntityId, playback: Entity<Playback>) -> Self {
        Self {
            id,
            host,
            playback,
            rails: Vec::new(),
        }
    }

    fn tag(&self, kind: &str, place: usize) -> SharedString {
        SharedString::from(format!("{}-{kind}-{place}", self.id))
    }

    /// Draws loading rows through the page edges, with their headings inside the content inset.
    pub(crate) fn pending(&self, width: Pixels, window: &Window, cx: &App) -> Vec<AnyElement> {
        let theme = *cx.theme();
        let layout = CardGrid::layout(width, window);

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
                    .child(
                        div()
                            .flex()
                            .px(theme.metrics.inset)
                            .gap(row_gap(width, layout))
                            .overflow_hidden()
                            .children((0..=layout.columns).map(|place| {
                                Card::skeleton(self.tag("pending", shelf * 100 + place))
                                    .tile(layout.card)
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    pub(crate) fn reset(&mut self) {
        self.rails.clear();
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
        while self.rails.len() < sections.len() {
            let mut glide = Glide::default();
            glide.watch(self.host);
            self.rails.push((ScrollHandle::new(), glide));
        }
        for (scroll, glide) in &self.rails {
            glide.sync(scroll);
        }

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
                    Mode::Grid => shelves.rail(place, &sections, width, &holder, window, cx),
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
            Mode::Grid => Card::tile_height(CardGrid::layout(width, window).card, window, cx),
            Mode::List => {
                let lanes = lanes(width);
                let rows = section.items.len().min(lanes * ROWS).div_ceil(lanes);
                let row = snapped(theme.metrics.list_row, window);
                row * rows as f32 + LANE_GAP * rows.saturating_sub(1) as f32
            }
        };

        head + body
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
        let total = section.items.len().min(lanes * ROWS);
        let cards = section
            .items
            .iter()
            .take(total)
            .enumerate()
            .map(|(index, item)| {
                self.card(place * 100 + index, item, None, cx)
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
                div()
                    .flex()
                    .items_end()
                    .h(head(window, cx))
                    .child(shelf_heading(
                        self.tag("heading", place),
                        i18n::translate(&section.title),
                        cx,
                    )),
            )
            .child(spread(cards, lanes))
            .into_any_element()
    }

    /// A section's heading over its cards in a sideways scroller. The scroller reaches past the
    /// content by the page inset on either side and fades its cards out across that inset, so
    /// at rest the fades lie over empty room.
    fn rail(
        &self,
        place: usize,
        sections: &Rc<Vec<GenreSection>>,
        width: Pixels,
        me: &WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let Some(section) = sections.get(place) else {
            return div().into_any_element();
        };
        let layout = CardGrid::layout(width, window);
        let (handle, glide) = self.rails[place].clone();
        let crowded = section.items.len() > layout.columns;
        let feed = sections.clone();
        let drawn = me.clone();
        let card = layout.card;
        let tall = Card::tile_height(card, window, cx);
        let inset = cx.theme().metrics.inset;
        // The gap spreads the room the cards leave exactly, unlike the grid's whole-pixel gap,
        // so a full row ends on the content's right edge and an arrow press moves one row.
        let gap = row_gap(width, layout);
        let page = (card + gap) * layout.columns as f32;
        let line = heading_line(window, cx);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .px(cx.theme().metrics.inset)
                    .items_end()
                    .justify_between()
                    .gap_4()
                    .h(head(window, cx))
                    .child(shelf_heading(
                        self.tag("heading", place),
                        i18n::translate(&section.title),
                        cx,
                    ))
                    .when(crowded, |this| {
                        this.child(self.arrows(place, page, line, &handle, &glide, me))
                    }),
            )
            .child(Hold::new(
                (self.id, place),
                Axis::Horizontal,
                &handle,
                div()
                    .id((self.id, place))
                    .w_full()
                    .px(inset)
                    .h(tall)
                    .fade_sides(inset, inset)
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&handle)
                    .on_scroll({
                        let scroll = handle.clone();
                        move |event: &ScrollEvent, window, cx| {
                            ui::hold_swipe(event, &scroll, cx);
                            if !sideways(event) {
                                return;
                            }
                            glide.nudge(&scroll, window);
                        }
                    })
                    .child(
                        Deck::new(self.tag("rail", place))
                            .across()
                            .hold()
                            .rows(section.items.iter().map(|_| card))
                            .gap(gap)
                            .draw(move |index, _, cx| {
                                let Some(view) = drawn.upgrade() else {
                                    return div().into_any_element();
                                };
                                let Some(items) = feed.get(place).map(|section| &section.items)
                                else {
                                    return div().into_any_element();
                                };
                                let Some(item) = items.get(index) else {
                                    return div().into_any_element();
                                };

                                view.read(cx)
                                    .card(place * 100 + index, item, Some(card), cx)
                                    .aria_position_in_set(index + 1)
                                    .aria_size_of_set(items.len())
                                    .into_any_element()
                            }),
                    ),
            ))
            .into_any_element()
    }

    fn arrows(
        &self,
        place: usize,
        page: Pixels,
        line: Pixels,
        handle: &ScrollHandle,
        glide: &Glide,
        me: &WeakEntity<Self>,
    ) -> AnyElement {
        let at = glide.goal(handle).x;
        let reach = handle.max_offset().x;

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            // As tall as the heading's line and at the bottom of the head with it, so the
            // arrows centre on the title.
            .h(line)
            .child(
                self.arrow(self.tag("previous", place), false, page, handle, glide, me)
                    .disabled(at >= -STEADY),
            )
            .child(
                self.arrow(self.tag("next", place), true, page, handle, glide, me)
                    .disabled(reach > Pixels::ZERO && at <= STEADY - reach),
            )
            .into_any_element()
    }

    fn arrow(
        &self,
        id: impl Into<ElementId>,
        forward: bool,
        page: Pixels,
        handle: &ScrollHandle,
        glide: &Glide,
        me: &WeakEntity<Self>,
    ) -> Button {
        let handle = handle.clone();
        let glide = glide.clone();
        let me = me.clone();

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
            .on_click(move |_, window, cx| {
                slide(&handle, &glide, forward, Some(page), window);
                me.update(cx, |_, cx| cx.notify()).ok();
            })
    }

    fn card(&self, id: usize, item: &GenreItem, tile: Option<Pixels>, cx: &App) -> Card {
        cards::item_card(slot("item", id), item, &self.playback, cx)
            .map(|card| dressed(card, tile, cx))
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
pub(crate) fn categories(id: &str, directory: &Directory, width: Pixels, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    let gap = theme.metrics.pad;
    let columns = lanes(width);
    let tile = (width - gap * columns.saturating_sub(1) as f32) / columns as f32;
    let genres = &directory.genres;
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
                            let cover = directory.covers[index].clone();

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

/// The collections the cards of `sections` play, which are what a page of shelves shows of
/// playback besides the current track.
pub(crate) fn origins(sections: &[GenreSection]) -> Vec<Origin> {
    sections
        .iter()
        .flat_map(|section| &section.items)
        .filter_map(|item| match item {
            GenreItem::Album(album) => Some(Origin::album(album.id.clone())),
            GenreItem::Playlist(playlist) => Some(Origin::playlist(playlist.id.clone())),
            GenreItem::Artist(artist) => Some(Origin::artist(artist.id.clone())),
            GenreItem::Genre(_) | GenreItem::Track(_) => None,
        })
        .collect()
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
pub(crate) fn heading_line(window: &Window, cx: &App) -> Pixels {
    let size = cx.theme().text(Text::Title);
    window.pixel_snap(
        window
            .text_style()
            .line_height
            .to_pixels(size.into(), window.rem_size()),
    )
}

fn head(window: &Window, cx: &App) -> Pixels {
    let theme = *cx.theme();

    snapped(theme.text(Text::Title) * LEADING, window).max(theme.metrics.control_small)
}

/// The gap between a rail's cards that makes `layout.columns` of them span `width` exactly.
/// A rail of one column keeps the usual gap to the card after it.
fn row_gap(width: Pixels, layout: CardLayout) -> Pixels {
    match layout.columns > 1 {
        true => (width - layout.card * layout.columns as f32) / (layout.columns - 1) as f32,
        false => RAIL_GAP,
    }
}

fn dressed(card: Card, tile: Option<Pixels>, cx: &App) -> Card {
    match tile {
        Some(width) => card.tile(width).flat(),
        None => card.bg(cx.theme().secondary),
    }
}

/// Glides a rail one page sideways: `page` when the caller knows its row of cards, the
/// scroller's width otherwise.
fn slide(
    handle: &ScrollHandle,
    glide: &Glide,
    forward: bool,
    page: Option<Pixels>,
    window: &mut Window,
) {
    let page = page.unwrap_or_else(|| handle.bounds().size.width);
    let at = glide.goal(handle);
    let next = match forward {
        true => at.x - page,
        false => at.x + page,
    };

    glide.aim(handle, point(next, at.y), window);
}

/// One horizontal card rail outside a shelf page: a heading with paging arrows over a
/// sideways scroller. Artist and album pages draw their recommendations with these, so
/// neither rebuilds the scroll plumbing a shelf keeps for its sections.
pub(crate) struct Rail {
    scroll: ScrollHandle,
    glide: Glide,
}

impl Rail {
    /// A rail that reports its scrolls to `host`, the page holding it.
    pub(crate) fn new(host: EntityId) -> Self {
        let mut glide = Glide::default();
        glide.watch(host);
        Self {
            scroll: ScrollHandle::new(),
            glide,
        }
    }

    /// Catches the glide up with its scroller before the frame draws it.
    pub(crate) fn sync(&self) {
        self.glide.sync(&self.scroll);
    }

    /// The rail under its heading: the title with paging arrows beside it while the cards
    /// overflow, and the cards in a sideways scroller. `notify` repaints the page holding the rail, which the arrows
    /// need to refresh themselves.
    pub(crate) fn render(
        &self,
        spec: RailSpec,
        window: &Window,
        cx: &mut App,
        notify: &Rc<dyn Fn(&mut App)>,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> AnyElement {
        let RailSpec {
            tag,
            place,
            title,
            count,
            tile,
            columns,
        } = spec;
        let tall = Card::tile_height(tile, window, cx);
        let inset = cx.theme().metrics.inset;
        let scrolled = self.scroll.clone();
        let glided = self.glide.clone();
        let arrows = match count > columns {
            true => Some(arrows(tag, place, &self.scroll, &self.glide, notify)),
            false => None,
        };

        div()
            .flex()
            .flex_col()
            .mx(-inset)
            .gap_3()
            .child(
                div()
                    .flex()
                    .px(inset)
                    .items_end()
                    .justify_between()
                    .gap_4()
                    .h(head(window, cx))
                    .child(shelf_heading(
                        SharedString::from(format!("{tag}-heading-{place}")),
                        title,
                        cx,
                    ))
                    .children(arrows),
            )
            .child(Hold::new(
                (tag, place),
                Axis::Horizontal,
                &self.scroll,
                div()
                    .id((tag, place))
                    .w_full()
                    .px(inset)
                    .h(tall)
                    .fade_sides(inset, inset)
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll)
                    .on_scroll(move |event: &ScrollEvent, window, cx| {
                        ui::hold_swipe(event, &scrolled, cx);
                        if !sideways(event) {
                            return;
                        }
                        glided.nudge(&scrolled, window);
                    })
                    .child(
                        Deck::new(SharedString::from(format!("{tag}-rail-{place}")))
                            .across()
                            .hold()
                            .rows(std::iter::repeat_n(tile, count))
                            .gap(RAIL_GAP)
                            .draw(draw),
                    ),
            ))
            .into_any_element()
    }

    /// The rail while its cards are still on their way: the heading over skeleton tiles.
    pub(crate) fn pending(
        title: SharedString,
        tile: Pixels,
        columns: usize,
        window: &Window,
        cx: &mut App,
    ) -> AnyElement {
        let tall = Card::tile_height(tile, window, cx);
        let inset = cx.theme().metrics.inset;

        div()
            .flex()
            .flex_col()
            .mx(-inset)
            .gap_3()
            .child(
                div()
                    .flex()
                    .px(inset)
                    .items_end()
                    .h(head(window, cx))
                    .child(shelf_heading(
                        SharedString::from(format!("rail-pending-heading-{title}")),
                        title,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .px(inset)
                    .h(tall)
                    .gap(RAIL_GAP)
                    .overflow_hidden()
                    .children((0..=columns).map(|place| {
                        Card::skeleton(("rail-pending", place))
                            .tile(tile)
                            .into_any_element()
                    })),
            )
            .into_any_element()
    }
}

/// What a rail draws: its heading and the cards behind it. `tile` is how wide one card
/// stands and `columns` how many fit across, which is what decides whether the paging
/// arrows show.
pub(crate) struct RailSpec {
    pub tag: &'static str,
    pub place: usize,
    pub title: SharedString,
    pub count: usize,
    pub tile: Pixels,
    pub columns: usize,
}

/// The paging arrows of a rail head, which is what tells a crowded rail from a short one.
fn arrows(
    tag: &'static str,
    place: usize,
    scroll: &ScrollHandle,
    glide: &Glide,
    notify: &Rc<dyn Fn(&mut App)>,
) -> AnyElement {
    let at = glide.goal(scroll).x;
    let reach = scroll.max_offset().x;

    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(
            arrow(
                SharedString::from(format!("{tag}-previous-{place}")),
                false,
                scroll,
                glide,
                notify,
            )
            .disabled(at >= -STEADY),
        )
        .child(
            arrow(
                SharedString::from(format!("{tag}-next-{place}")),
                true,
                scroll,
                glide,
                notify,
            )
            .disabled(reach > Pixels::ZERO && at <= STEADY - reach),
        )
        .into_any_element()
}

fn arrow(
    id: SharedString,
    forward: bool,
    scroll: &ScrollHandle,
    glide: &Glide,
    notify: &Rc<dyn Fn(&mut App)>,
) -> Button {
    let scroll = scroll.clone();
    let glide = glide.clone();
    let notify = notify.clone();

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
        .on_click(move |_, window, cx| {
            slide(&scroll, &glide, forward, None, window);
            notify(cx);
        })
}

fn slot(kind: &'static str, place: usize) -> ElementId {
    ElementId::NamedInteger(SharedString::new_static(kind), place as u64)
}

/// Whether a wheel event should glide a rail. Only a notched wheel moving sideways does, since a
/// trackpad scrolls the rail itself and a vertical notch belongs to the page.
fn sideways(event: &ScrollEvent) -> bool {
    !event.delta.precise() && event.delta.pixel_delta(px(1.)).x != Pixels::ZERO
}

/// A shelf or rail title as a level two heading, so screen readers can jump from one shelf to
/// the next. `id` has to be unique on the page.
fn shelf_heading(id: impl Into<ElementId>, title: SharedString, cx: &App) -> Stateful<Div> {
    heading(title.clone(), cx)
        .id(id)
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(title)
}

#[cfg(test)]
mod tests {
    use music::{Album, Genre, GenreItem, GenreSection, Track};
    use state::Origin;

    use super::{Directory, origins};

    fn genre(id: &str, cover: Option<&str>) -> GenreItem {
        GenreItem::Genre(Genre {
            id: id.to_owned(),
            name: id.to_owned(),
            cover: cover.map(str::to_owned),
        })
    }

    fn section(items: Vec<GenreItem>) -> GenreSection {
        GenreSection {
            title: String::new(),
            items,
        }
    }

    #[test]
    fn a_directory_drops_the_covers_its_tiles_share() {
        let sections = [
            section(vec![genre("pop", Some("same")), genre("rock", Some("own"))]),
            section(vec![genre("jazz", Some("same")), genre("folk", None)]),
        ];
        let directory = Directory::of(&sections).unwrap();

        assert_eq!(directory.genres.len(), 4);
        assert_eq!(directory.covers, [None, Some("own".to_owned()), None, None]);
    }

    #[test]
    fn a_shelf_of_anything_but_genres_is_no_directory() {
        let album = GenreItem::Album(Album::default());
        assert!(Directory::of(&[section(vec![genre("pop", None), album])]).is_none());
        assert!(Directory::of(&[]).is_none());
    }

    #[test]
    fn only_collections_play_from_a_shelf() {
        let sections = [section(vec![
            GenreItem::Album(Album {
                id: "album".to_owned(),
                ..Default::default()
            }),
            genre("pop", None),
            GenreItem::Track(Track::default()),
        ])];
        assert_eq!(origins(&sections), [Origin::album("album")]);
    }
}
