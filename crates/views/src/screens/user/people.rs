//! The page that lists who follows an account or whom it follows. `state::People` reads the list
//! a page at a time, and this asks for more as the last rows come into view.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Render, ScrollHandle, SharedString, Window, div};
use i18n::t;
use music::{Circle, Contributor, Follower};
use router::{Destination, Link as _, replace, trail};
use state::{Peek, People, Shelf};
use ui::{
    ActiveTheme as _, Deck, Emphasis, Emphasized as _, Scrollbar, Skeleton, Steady, TabBar, Text,
    Vacancy, snapped,
};

use super::side::{SIDES, Side};
use crate::chrome::{Chrome, jam};
use crate::shared::account::{PERSON, account_page};
use crate::shared::page::Page;
use crate::shared::person_row::{opening, person_row};
use crate::shared::places::Places;
use crate::shared::shelves::lanes;
use crate::shared::trouble;

/// How many rows before the end of those read so far the next page is asked for.
const AHEAD: usize = 8;
/// How many skeleton rows stand in for the first page.
const PENDING: usize = 8;
/// How wide the skeleton of a name reaches, as a part of its row.
const PENDING_NAME: f32 = 0.5;

pub(crate) struct PeopleView {
    people: Entity<People>,
    /// The list on show, so only another one moves the page.
    shown: Option<(String, Circle)>,
    places: Places<(String, Circle)>,
    /// Whether the switch between the two sides of the account was just pressed.
    switching: bool,
    scrollbar: Entity<Scrollbar>,
    width: Steady,
}

impl PeopleView {
    pub(crate) fn new(people: Entity<People>, cx: &mut Context<Self>) -> Self {
        let id = cx.entity_id();
        cx.observe(&people, |this, _, cx| this.follow(cx)).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let scroll = ScrollHandle::new();

        Self {
            people,
            shown: None,
            places: Places::new(scroll.clone()),
            switching: false,
            scrollbar: cx.new(|_| Scrollbar::new(scroll).watching(id)),
            width: Steady::default(),
        }
    }

    /// Takes in which list is up now. One the listener comes back to stands where it was left,
    /// with Back and Forward as well as with the switch between the two sides of an account.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let people = self.people.read(cx);
        let around = people.around().map(|(id, circle)| (id.to_owned(), circle));
        if self.shown != around {
            let switched = std::mem::take(&mut self.switching);
            let resumed = switched || trail(cx).read(cx).returned();
            let resumed = resumed && !people.people().is_empty();
            let left = std::mem::replace(&mut self.shown, around);
            self.places.turn(left, self.shown.as_ref(), resumed);
        }
        cx.notify();
    }

    /// Whose list this is, as a way back to their page, over the switch between its two sides.
    fn header(&self, id: &str, circle: Circle, window: &Window, cx: &Context<Self>) -> AnyElement {
        let around = id.to_owned();
        let sides = TabBar::segmented(
            "people-sides",
            SIDES.iter().map(|side| (side.circle, side.label())),
            circle,
            cx.listener(move |this, side: &Circle, _, cx| {
                this.switching = *side != circle;
                replace(Side::of(*side).page(&around), cx);
            }),
        )
        .name(t!("people-sides"));

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(Account {
                who: self.people.read(cx).who().cloned(),
                page: account_page(id, Shelf::Streaming, cx),
            })
            // the column would stretch the bar to its full width
            .child(div().flex().child(sides))
            .mb(snapped(cx.theme().metrics.pad, window))
            .into_any_element()
    }

    /// The people read so far in as many columns as fit, or skeletons while there are none yet.
    fn list(&self, circle: Circle, window: &Window, cx: &App) -> AnyElement {
        let people = self.people.read(cx);
        let count = people.people().len();
        if !people.is_loading() && count == 0 && !people.has_more() {
            return Vacancy::new(Side::of(circle).vacancy())
                .icon(PERSON)
                .spoken("people-empty")
                .into_any_element();
        }

        let theme = *cx.theme();
        let columns = lanes(self.width.get());
        let height = snapped(theme.metrics.list_row, window);
        // a row of skeletons closes the list while more of it is to come
        let filled = count.div_ceil(columns);
        let rows = match (count, people.has_more()) {
            (0, _) => PENDING,
            (_, true) => filled + 1,
            (_, false) => filled,
        };
        let more = people.has_more();
        let list = self.people.clone();
        let deck = Deck::new("people-rows")
            .hold_items((0..rows).map(|row| row * columns))
            .rows(std::iter::repeat_n(height, rows))
            .draw(move |row, _, cx| {
                if more && row + AHEAD >= filled && count > 0 {
                    let list = list.clone();
                    cx.defer(move |cx| list.update(cx, |list, cx| list.more(cx)));
                }
                let people = list.read(cx);
                let cells = (row * columns..(row + 1) * columns).map(|place| {
                    let cell = match people.people().get(place) {
                        Some(person) => person_of(person, (place, count), cx),
                        None if row >= filled => pending(cx),
                        None => div().into_any_element(),
                    };
                    div().flex_1().min_w_0().child(cell)
                });
                div()
                    .flex()
                    .items_center()
                    .h(height)
                    .gap_2()
                    .children(cells)
                    .into_any_element()
            });

        // the rows pad themselves for their hover, so they step out by as much
        div()
            .id("people-list")
            .role(Role::List)
            .aria_label(Side::of(circle).label())
            .mx(-theme.metrics.pad)
            .child(deck)
            .into_any_element()
    }

    /// The page a list that did not load shows. Opening it again is the retry.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let people = self.people.read(cx);
        let (id, circle) = people.around()?;
        let reason = match trouble::unreachable(Shelf::Streaming, cx) {
            true => None,
            false => Some(people.error()?.to_owned()),
        };
        let (id, people) = (id.to_owned(), self.people.clone());

        Some(
            trouble::lost(
                "people-lost",
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| people.update(cx, |people, cx| people.open(&id, circle, cx)),
                cx,
            )
            .size_full()
            .into_any_element(),
        )
    }
}

impl Render for PeopleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(failure) = self.failure(cx) {
            return div()
                .id("people-failure")
                .role(Role::Alert)
                .flex()
                .flex_col()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let pad = cx.theme().metrics.inset;
        self.width.follow(Page::content_width(window, pad * 2., cx));
        let body = self.shown.as_ref().map(|(id, circle)| {
            div()
                .flex()
                .flex_col()
                .gap_4()
                .child(self.header(id, *circle, window, cx))
                .child(self.list(*circle, window, cx))
        });

        Page::new("people", &self.scrollbar)
            .hold()
            .side(pad)
            .py(pad)
            .children(body)
            .into_any_element()
    }
}

/// The account a list is around, as the title of its page: the face and the name, which open the
/// account's own page. Skeletons stand in until someone says who it is.
#[derive(IntoElement)]
struct Account {
    who: Option<Contributor>,
    page: Option<Destination>,
}

impl RenderOnce for Account {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let face = theme.metrics.list_row;
        let size = theme.text(Text::Display);
        // the row opens the page, so it is no wider than what it shows
        let row = div()
            .flex()
            .self_start()
            .max_w_full()
            .items_center()
            .gap_4()
            .min_w_0();
        let Some(who) = self.who else {
            return row
                .child(Skeleton::new().circle().flex_none().size(face))
                .child(Skeleton::new().w(theme.metrics.cover).h(size))
                .into_any_element();
        };
        let name = SharedString::from(who.name.clone());
        row.id("people-account")
            .when_some(self.page, |this, page| {
                this.aria_label(t!("common-open-named", name = name.as_ref()))
                    .hover(|style| style.underline())
                    .link(page)
            })
            .child(jam::adder_face(&who, face))
            .child(
                div()
                    .id("people-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(name.clone())
                    .min_w_0()
                    .text_size(size)
                    .emphasis(Emphasis::Title)
                    .child(ui::ClippedText::new("name", name)),
            )
            .into_any_element()
    }
}

/// One person in the list, whose row opens their artist page where that stands for them and
/// their profile otherwise.
fn person_of(person: &Follower, (place, count): (usize, usize), cx: &App) -> AnyElement {
    let Follower { who, artist } = person;
    let name = SharedString::from(who.name.clone());
    let page = match artist {
        Some(artist) => Some(Destination::Artist(SharedString::from(artist.text()))),
        None => account_page(&who.id, Shelf::Streaming, cx),
    };
    let row = person_row(SharedString::from(format!("person-{}", who.id)), cx)
        .aria_label(name.clone())
        .aria_position_in_set(place + 1)
        .aria_size_of_set(count)
        .child(jam::adder_face(who, cx.theme().metrics.thumb))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .emphasis(Emphasis::Name)
                .child(ui::ClippedText::new("name", name)),
        );
    opening(row, page, artist.clone().map(Peek::Artist), cx)
}

/// The skeleton of one person's row.
fn pending(cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_3()
        .px(theme.metrics.pad)
        .child(
            Skeleton::new()
                .circle()
                .flex_none()
                .size(theme.metrics.thumb),
        )
        .child(
            Skeleton::new()
                .w(gpui::relative(PENDING_NAME))
                .h(theme.metrics.pad),
        )
        .into_any_element()
}
