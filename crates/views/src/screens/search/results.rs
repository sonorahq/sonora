//! The results of a search as one page that scrolls as a whole: the best match, then a part for
//! each kind of hit under a heading of its own.

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FontWeight, MouseButton, Pixels, SharedString, Window, div};
use i18n::t;
use state::{Hit, Kind};
use ui::{ActiveTheme as _, Card, InlineLinks, Pinnable, Smooth as _, Text, Vacancy};

use super::walk::{Part, Way};
use super::{HitMenu, ListSeat, SearchView, cover, menu, on_search_page, pressed, search_in_bar};
use crate::chrome::Chrome;
use crate::shared::account::PERSON;
use crate::shared::ahead::CardAhead as _;
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::cards;
use crate::shared::hits::{HitCard as _, KindName as _};
use crate::shared::page::Page;
use crate::shared::picks::RowRail;
use crate::shared::pins::Pinned as _;
use crate::shared::shelves::{self, CardRail, PagedHead, STACK_GAP};

/// The side of the cover of the best match and the room around it.
const BEST_ART: Pixels = gpui::px(76.);
const BEST_PAD: Pixels = gpui::px(10.);
/// What the ids of the rails of the page start with.
const RAILS: &str = "search-rail";
const SEARCH_ICON: &str = "icons/search.svg";

/// What the page shows of the search: the parts that are in, from the top, and the one that is on
/// its way.
struct Found {
    best: bool,
    /// Each part under the best match with where its hits lie in the search.
    parts: Vec<(Part, Rc<[usize]>)>,
    waiting: Option<Part>,
}

impl Found {
    /// The parts on the page with how many hits each holds, as the arrow keys walk them.
    fn steps(&self) -> Vec<(Part, usize)> {
        self.best
            .then_some((Part::Best, 1))
            .into_iter()
            .chain(self.parts.iter().map(|(part, hits)| (*part, hits.len())))
            .collect()
    }

    fn hits(&self, part: Part) -> Option<&Rc<[usize]>> {
        self.parts
            .iter()
            .find_map(|(on, hits)| (*on == part).then_some(hits))
    }
}

impl SearchView {
    /// How far below the top of the page its content starts: under the floating field, unless a
    /// bar holds that.
    pub(super) fn head(&self, cx: &App) -> Pixels {
        let metrics = cx.theme().metrics;
        let settings = state::Sonora::global(cx).settings.read(cx);
        match search_in_bar(settings) {
            true => metrics.inset,
            false => metrics.inset * 2. + metrics.field,
        }
    }

    /// Sorts the hits into the parts of the page. While the kinds land one by one only those with
    /// nothing missing above them are in, so a kind that lands never pushes down what is on show.
    fn found(&self, cx: &App) -> Found {
        let search = self.search.read(cx);
        let best = search.best().is_some();
        let mut parts: Vec<(Part, Vec<usize>)> = Vec::new();
        for (at, hit) in search.shown().iter().enumerate() {
            if search.is_best(hit) {
                continue;
            }
            let part = Part::of(hit.kind());
            match parts.iter_mut().find(|(on, _)| *on == part) {
                Some((_, hits)) => hits.push(at),
                None => parts.push((part, vec![at])),
            }
        }
        parts.sort_by_key(|(part, _)| *part);
        let missing = |part: &Part| match part {
            Part::Best => !best,
            // The listener's own stations are there at once, and few searches find any.
            Part::Stations => false,
            part => parts.iter().all(|(on, _)| on != part),
        };
        let waiting = Part::ALL
            .into_iter()
            .find(|part| search.is_loading() && missing(part));
        if let Some(waiting) = waiting {
            parts.retain(|(part, _)| *part < waiting);
        }
        Found {
            best,
            parts: parts
                .into_iter()
                .map(|(part, hits)| (part, hits.into()))
                .collect(),
            waiting,
        }
    }

    /// The hit the arrow keys stand on in the results.
    pub(super) fn selected_hit(&self, cx: &App) -> Option<Hit> {
        if !on_search_page(cx) {
            return None;
        }
        let (part, hit) = self.walk.at()?;
        let search = self.search.read(cx);
        if part == Part::Best {
            return search.best().cloned();
        }
        let at = *self.found(cx).hits(part)?.get(hit)?;
        search.shown().get(at).cloned()
    }

    /// Takes the arrow keys a step through the results. Up from the first of them goes back to
    /// the field.
    pub(super) fn go(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        if !on_search_page(cx) || !self.walk.step(way, &self.found(cx).steps()) {
            return;
        }
        self.stood = self.selected_hit(cx).map(|hit| hit.key());
        match self.walk.at() {
            Some(_) => {
                window.focus(&self.focus, cx);
                self.reveal(window, cx);
            }
            None => self.return_to_field(window, cx),
        }
        cx.notify();
    }

    /// Keeps the arrow keys on the hit they stand on after more hits landed, or on the same place
    /// when that hit is gone.
    pub(super) fn keep_walk(&mut self, cx: &App) {
        let Some((part, hit)) = self.walk.at() else {
            return;
        };
        let found = self.found(cx);
        if part == Part::Best && found.best {
            return;
        }
        let shown = self.search.read(cx).shown();
        let Some(hits) = found.hits(part) else {
            self.walk.leave();
            return;
        };
        let kept = self.stood.as_ref().and_then(|stood| {
            hits.iter()
                .position(|at| shown.get(*at).is_some_and(|hit| hit.key() == *stood))
        });
        self.walk
            .stand(part, kept.unwrap_or_else(|| hit.min(hits.len() - 1)));
    }

    /// Scrolls the page until the hit the arrow keys stand on shows between the field and the
    /// player bar. The heading of its part comes along when it is the first under that.
    fn reveal(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((part, hit)) = self.walk.at() else {
            return;
        };
        let steps = self.found(cx).steps();
        let Some(place) = steps.iter().position(|(on, _)| *on == part) else {
            return;
        };
        let (scroll, goal) = {
            let bar = self.results.read(cx);
            (bar.scroll().clone(), -bar.goal())
        };
        let Some((first, on)) = scroll.bounds_for_item(0).zip(scroll.bounds_for_item(place)) else {
            return;
        };
        let above = on.top() - first.top();
        let (from, to) = match part.deep() {
            1 => (above, above + on.size.height),
            deep => {
                let row = hit % deep;
                let (from, to) = RowRail::span(row, window, cx);
                match row {
                    0 => (above, above + to),
                    _ => (above + from, above + to),
                }
            }
        };
        let covered = self.head(cx) + Chrome::foot_room(cx.theme().metrics.inset, cx);
        let least = to + covered - scroll.bounds().size.height;
        let aim = goal.max(least).min(from).max(Pixels::ZERO);
        if aim != goal {
            self.results.update(cx, |bar, _| bar.aim(-aim, window));
        }
    }

    /// The results page, its content starting `top` below the sheet's edge.
    pub(super) fn results(&self, top: Pixels, window: &Window, cx: &Context<Self>) -> AnyElement {
        let found = self.found(cx);
        if !found.best && found.parts.is_empty() && found.waiting.is_none() {
            return Vacancy::new(t!("search-no-matches"))
                .icon(SEARCH_ICON)
                .spoken("search-none")
                .size_full()
                .pt(top)
                .pb(Chrome::bottom(cx))
                .into_any_element();
        }
        let inset = cx.theme().metrics.inset;
        let width = Page::content_width(window, inset * 2., cx);
        let best = match found.waiting {
            Some(Part::Best) => Some(ghost(cx)),
            _ => self.best(cx),
        };
        let best = best.map(|card| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    PagedHead::new("search-best", t!("search-best-match"))
                        .h(shelves::head(window, cx)),
                )
                .child(card)
                .into_any_element()
        });
        // The rails reach through the page edges, the way the shelves on Home do.
        let parts = found
            .parts
            .iter()
            .map(|(part, hits)| self.part(*part, Some(hits.clone()), width, cx))
            .chain(
                found
                    .waiting
                    .map(|part| match part {
                        Part::Best => Part::Songs,
                        part => part,
                    })
                    .map(|part| self.part(part, None, width, cx)),
            )
            .map(|part| div().mx(-inset).child(part).into_any_element());

        Page::new("search-results", &self.results)
            .hold()
            .side(inset)
            .pt(top)
            .children(
                best.into_iter()
                    .chain(parts)
                    .map(|part| div().pb(STACK_GAP).child(part)),
            )
            .into_any_element()
    }

    /// One kind of hit as a rail under its heading, or placeholders for one that is on its way.
    fn part(
        &self,
        part: Part,
        hits: Option<Rc<[usize]>>,
        width: Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let search = self.search.read(cx);
        let (title, subject) = (part.title(), search.query().to_owned());
        let (place, aimed) = (part as usize, self.walk.within(part));
        let me = cx.entity().downgrade();
        let total = hits.as_ref().map(|hits| hits.len());
        let draw = move |index: usize, _: &mut Window, cx: &mut App| {
            let view = me.upgrade()?;
            let this = view.read(cx);
            let hits = hits.as_ref()?;
            let hit = this.search.read(cx).shown().get(*hits.get(index)?)?;
            let seat = ListSeat::new(index, hits.len(), this.walk.within(part) == Some(index));
            let card = this.row(hit, index, seat, false, &me, cx);
            Some(match part {
                Part::Artists => card
                    // An artist nothing is saved of has only its kind to say, as all of them do.
                    .when(hit.meta(false) == hit.kind().noun(), |card| card.meta("")),
                Part::Albums | Part::Playlists => card.weight(FontWeight::MEDIUM),
                Part::Best | Part::Songs | Part::Stations => card,
            })
        };
        let rail = match part {
            Part::Best | Part::Songs | Part::Stations => {
                let rail = RowRail::new(RAILS, place, title.clone(), width)
                    .subject(subject)
                    .aimed(aimed)
                    .tall(search.is_loading() && part == Part::Songs);
                match total {
                    Some(total) => rail.rows(total, draw),
                    None => rail,
                }
                .into_any_element()
            }
            Part::Artists | Part::Albums | Part::Playlists => {
                let rail = CardRail::new(RAILS, place, title.clone(), width)
                    .subject(subject)
                    .aimed(aimed)
                    .when(part == Part::Artists, CardRail::faces);
                match total {
                    Some(total) => rail.cards(total, draw),
                    None => rail,
                }
                .into_any_element()
            }
        };

        div()
            .id(("search-part", place))
            .role(Role::ListBox)
            .aria_label(title)
            .child(rail)
            .into_any_element()
    }

    /// The best match as one wide quiet card, larger than the rows under it.
    fn best(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let theme = *cx.theme();
        let hit = self.search.read(cx).best()?;
        let chosen = self.walk.within(Part::Best).is_some();
        let me = cx.entity().downgrade();
        let kind = hit.kind();
        let rest = hit.meta(false);
        let artists = match hit {
            Hit::Song(track) => &*track.artist_refs,
            Hit::Album(album) => &album.artist_refs[..],
            Hit::Artist(_)
            | Hit::Playlist(_)
            | Hit::Radio(_)
            | Hit::Station(_)
            | Hit::Account(_) => &[][..],
        };
        let caption = match rest.is_empty() || rest == kind.noun() {
            true => div()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(kind.noun())
                .into_any_element(),
            false => cards::tagged(
                kind.noun(),
                InlineLinks::artists("best-artist-link", artists, rest, theme.muted_foreground)
                    .text_size(theme.text(Text::Small))
                    .truncate(),
                &theme,
            )
            .into_any_element(),
        };
        let name = SharedString::from(state::hit_name(hit).to_owned());
        // A round picture stands in a round end, unless the corners are to stay tight.
        let round = theme
            .capsule(BEST_ART + BEST_PAD * 2.)
            .max(theme.cover_ground(BEST_ART, BEST_PAD));

        Some(
            dressed(
                cards::marked_local(Card::new("best", name), hit.marks_local(cx)),
                cx,
            )
            .cover(cover(hit))
            .map(|card| match kind {
                Kind::Artist => card
                    .circle()
                    .fallback(ui::PinKind::Artist.icon())
                    .smooth(round),
                Kind::Account => card.circle().fallback(PERSON).smooth(round),
                Kind::Radio => card.fallback("icons/radio.svg").stops(),
                Kind::Station => card.fallback(ui::PinKind::Station.icon()),
                Kind::Song | Kind::Album | Kind::Playlist => card,
            })
            .when(self.current(hit), |card| card.tint(theme.primary))
            .bare_meta(caption)
            .when(chosen, |card| {
                card.bg(theme.table_active)
                    .aria_selected(true)
                    .aria_active_descendant()
            })
            .when_some(self.transport(hit, &me, cx), |card, (playing, play)| {
                card.play(playing, play)
            })
            .when_some(hit.pin(), Pinnable::pin)
            .when(hit.opens(), |card| card.press(pressed(hit, &me)))
            .when_some(hit.peek(), |card, peek| card.reads_ahead(peek))
            .when_some(HitMenu::of(hit, cx), |card, target| {
                card.on_mouse_down(MouseButton::Right, menu(target, &me))
            })
            .aria_description(kind.noun())
            .into_any_element(),
        )
    }
}

impl Part {
    fn title(self) -> SharedString {
        match self {
            Self::Best => t!("search-best-match"),
            Self::Songs => t!("nav-songs"),
            Self::Stations => t!("search-stations"),
            Self::Artists => t!("search-artists"),
            Self::Albums => t!("nav-albums"),
            Self::Playlists => t!("nav-playlists"),
        }
    }
}

/// The card of the best match in its own measures, on its quiet ground.
fn dressed(card: Card, cx: &App) -> Card {
    let theme = cx.theme();
    card.art(BEST_ART)
        .size(Text::Large)
        .weight(FontWeight::SEMIBOLD)
        .flat()
        .gap_4()
        .p(BEST_PAD)
        .bg(theme.control_wide)
        .smooth(theme.cover_ground(BEST_ART, BEST_PAD))
}

/// What stands in for the best match while the first hits are on their way.
fn ghost(cx: &App) -> AnyElement {
    dressed(Card::skeleton("best-waiting"), cx).into_any_element()
}
