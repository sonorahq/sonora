//! The Friends panel of the right sidebar: who the listener is friends with on their Sonora account,
//! what each of them plays, who asked to be one, and inviting them to a Sonora Session.
//! `state::Friends` answers everything, and this only draws it.

mod card;
mod feed;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, Focusable as _, MouseButton,
    MouseDownEvent, Pixels, Point, Render, ScrollHandle, SharedString, Stateful, Task, Window,
    deferred, div, px, svg,
};
use i18n::t;
use input::SUGGEST_CONTEXT;
use music::SongRef;
use router::{Destination, NavigationEvent, SettingsPage, navigate, trail};
use state::{
    Echo, Friend, FriendSong, Friends as State, FriendsState, Person, SongFinder, SongFound, Sonora,
};
use ui::{
    ActiveTheme as _, Artwork, Avatar, Button, ClippedText, Dismiss, FORM_CONTEXT,
    FocusAfterFrame as _, FocusFallback, Folds, Glass as _, Glowing as _, Input, LEADING, Label,
    Linger, Menu, MenuItem, Panorama, Popup, Rising as _, Scrollbar, Scroller, SelectNext,
    SelectPrevious, Smooth as _, Submit, Text, Unfold, Unroll, blurring, popover_fill, snapped,
};

use crate::chrome::jam;
use crate::shared::confirm::{Confirm, Kind};
use crate::shared::copy_text;
use crate::shared::now_playing::title_page;

/// The border of the window that adds a friend.
const EDGE: Pixels = px(1.);
/// The picture of a person, in controls.
const FACE: f32 = 1.25;
/// The cover on the corner of a picture, as a part of the picture, how far it reaches past the
/// corner, as a part of the cover, its corners in the theme's radii, and the ring around it.
const COVER: f32 = 0.5;
const COVER_REACH: f32 = 0.1;
const COVER_CORNER: f32 = 0.35;
const COVER_RING: Pixels = px(2.);
/// How many friends have their banners loaded ahead.
const PREPARED: usize = 40;
/// How long the next song of a friend waits for its cover before it shows without one.
const PATIENCE: Duration = Duration::from_secs(5);

/// What a button does with the person of the name it is given.
type Run = fn(&mut State, &str, &mut Context<State>);

/// What the row of a friend shows while the cover of their next song loads: the song before it, or
/// nothing if they did not listen. It ends by itself after [`PATIENCE`].
struct Held {
    song: Option<FriendSong>,
    _over: Task<()>,
}

pub(crate) struct Friends {
    friends: Entity<State>,
    /// Finds the songs the friends play on the listener's provider.
    finder: Entity<SongFinder>,
    /// What each friend plays as last read, by their name.
    playing: HashMap<String, Option<FriendSong>>,
    /// The friends whose next song waits for its cover, by their name.
    held: HashMap<String, Held>,
    /// Whether the window that adds a friend shows.
    adding: bool,
    /// The name of whoever the listener wants to add.
    field: Entity<Input>,
    /// What the field held as it last changed. It also redraws as its cursor blinks.
    typed: String,
    /// Whether the suggestions for what is typed show. Typing brings them back.
    offering: bool,
    /// The name of the suggestion the arrow keys are on.
    pick: Option<String>,
    /// The box of the suggestions, which stretches as they come and go.
    unfold: Unfold,
    /// Those who asked, the friends and those asked, whose rows fold as they come and go.
    asking: Section<Person>,
    people: Section<Friend>,
    asked: Section<Person>,
    /// What the friends played lately.
    echoes: Section<Echo>,
    unroll: Unroll,
    scrollbar: Entity<Scrollbar>,
    /// How many requests had gone through as the window was last closed for one.
    added: usize,
    /// The menu that is open.
    menu: Option<Pressed>,
    card: Option<card::Opened>,
    card_focus: FocusHandle,
    /// Redraws the open card as the song it shows goes on.
    beat: Option<Task<()>>,
    /// The part on show of each row beside which a card opens, by the id of the row.
    rows: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    /// Where the button that adds a friend was drawn last.
    button: Rc<Cell<Bounds<Pixels>>>,
}

impl Friends {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let friends = Sonora::global(cx).friends.clone();
        cx.observe(&friends, |this: &mut Self, friends, cx| {
            let added = friends.read(cx).added();
            if added != this.added {
                this.added = added;
                this.close(cx);
            }
            this.follow(cx);
            cx.notify();
        })
        .detach();
        // an invitation needs a session, which the buttons follow
        let listening = Sonora::global(cx).listening.clone();
        cx.observe(&listening, |_, _, cx| cx.notify()).detach();
        let finder = Sonora::global(cx).song_finder.clone();
        cx.observe(&finder, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&finder, |_, _, SongFound(track), cx| {
            if let Some(page) = title_page(track, cx) {
                navigate(page, cx);
            }
        })
        .detach();
        // a song found late must not pull the listener off the page they went to meanwhile
        cx.subscribe(&trail(cx), |this: &mut Self, _, _: &NavigationEvent, cx| {
            this.finder.update(cx, |finder, _| finder.let_go());
            this.close_card(cx);
        })
        .detach();
        let me = cx.entity_id();
        let scrollbar = cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(me));
        let field = cx.new(|cx| {
            Input::new("friends-add-hint", cx)
                .name("friends-add")
                .bare()
        });
        cx.observe(&field, |this: &mut Self, field, cx| {
            let typed = field.read(cx).text().to_owned();
            if typed == this.typed {
                return;
            }
            this.typed.clone_from(&typed);
            this.offering = true;
            this.pick = None;
            this.friends.update(cx, |friends, cx| {
                friends.retype(cx);
                friends.suggest(&typed, cx);
            });
            cx.notify();
        })
        .detach();
        let mut this = Self {
            added: friends.read(cx).added(),
            friends,
            finder,
            playing: HashMap::new(),
            held: HashMap::new(),
            adding: false,
            field,
            typed: String::new(),
            offering: false,
            pick: None,
            unfold: Unfold::default(),
            asking: Section::default(),
            people: Section::default(),
            asked: Section::default(),
            echoes: Section::default(),
            unroll: Unroll::new(Sonora::global(cx).settings.read(cx).friends_feed_open()),
            scrollbar,
            menu: None,
            card: None,
            card_focus: cx.focus_handle(),
            beat: None,
            rows: Rc::default(),
            button: Rc::default(),
        };
        this.follow(cx);
        this
    }

    /// Takes in what the friends play now. A song that follows another one waits for its cover, and
    /// the first one read of a friend shows at once.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let friends = self.friends.read(cx).circle().friends.clone();
        let known = |name: &String| friends.iter().any(|friend| friend.person.name == *name);
        self.playing.retain(|name, _| known(name));
        self.held.retain(|name, _| known(name));
        if self.card.as_ref().is_some_and(|card| !known(&card.name)) {
            self.close_card(cx);
        }
        for friend in friends {
            let name = friend.person.name;
            let now = friend.now;
            let before = self.playing.insert(name.clone(), now.clone());
            let (Some(before), Some(now)) = (before, now) else {
                self.held.remove(&name);
                continue;
            };
            if before.as_ref().is_some_and(|before| same(before, &now)) {
                continue;
            }
            let shown = self.held.remove(&name).map_or(before, |held| held.song);
            let waiting = name.clone();
            let over = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                this.update(cx, |this, cx| {
                    this.held.remove(&waiting);
                    cx.notify();
                })
                .ok();
            });
            let held = Held {
                song: shown,
                _over: over,
            };
            self.held.insert(name, held);
        }
    }

    /// Loads the covers of the songs that wait for one and shows those whose cover is there.
    fn release(&mut self, window: &mut Window, cx: &mut App) {
        let size = stamp_size(window, cx);
        let playing = &self.playing;
        self.held.retain(|name, _| {
            let next = playing.get(name).and_then(Option::as_ref);
            let cover = next.and_then(|next| next.song.cover.as_deref());
            !cover.is_some_and(|cover| Artwork::load(cover, size, window, cx))
        });
    }

    /// The song the row of the friend called `name` shows.
    fn shown(&self, name: &str) -> Option<&FriendSong> {
        match self.held.get(name) {
            Some(held) => held.song.as_ref(),
            None => self.playing.get(name)?.as_ref(),
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let name = self.field.read(cx).text().to_owned();
        self.friends
            .update(cx, |friends, cx| friends.add(&name, cx));
    }

    /// Shows the window that adds a friend, ready to type in.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = true;
        // a request may have failed after the window closed
        self.friends.update(cx, |friends, cx| friends.retype(cx));
        let field = self.field.read(cx).focus_handle(cx);
        field.focus_after_frame(window, cx);
        cx.notify();
    }

    /// Empties the window that adds a friend and puts it away.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.adding = false;
        self.unfold.reset();
        self.field.update(cx, |field, cx| field.set_text("", cx));
        self.friends.update(cx, |friends, cx| friends.retype(cx));
        cx.notify();
    }

    /// The names of the suggestions on show.
    fn offers(&self, cx: &App) -> Vec<String> {
        let friends = self.friends.read(cx);
        let shown = friends.suggested(&self.typed).filter(|_| self.offering);
        shown.map(|person| person.name.clone()).collect()
    }

    /// Moves the arrow keys `step` suggestions on, past either end to the other. It brings the
    /// suggestions back if they were put away.
    fn walk(&mut self, step: isize, cx: &mut Context<Self>) {
        cx.notify();
        if !self.offering {
            self.offering = true;
            return;
        }
        let names = self.offers(cx);
        let at = names
            .iter()
            .position(|name| Some(name) == self.pick.as_ref());
        let next = match (at, step) {
            (Some(at), step) => at as isize + step,
            (None, 1..) => 0,
            (None, _) => -1,
        };
        let next = next.rem_euclid(names.len().max(1) as isize) as usize;
        self.pick = names.get(next).cloned();
    }

    /// Asks the suggested `name` to be a friend. The field takes the name, for the listener to see
    /// what went wrong with it.
    fn choose(&mut self, name: &str, cx: &mut Context<Self>) {
        self.offering = false;
        self.pick = None;
        // not something to look for suggestions for
        name.clone_into(&mut self.typed);
        self.field
            .update(cx, |field, cx| field.set_text(name.to_owned(), cx));
        self.add(cx);
        cx.notify();
    }

    /// The button in the panel's title that opens and closes the window that adds a friend.
    fn adder(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.adding;
        let bounds = self.button.clone();
        div()
            .flex_none()
            .on_children_prepainted(move |drawn, _, _| {
                if let Some(drawn) = drawn.first() {
                    bounds.set(*drawn);
                }
            })
            .child(
                Button::new("friends-adder")
                    .ghost()
                    .small()
                    .icon("icons/user-round-plus.svg")
                    .name(t!("friends-add"))
                    // the tooltip would lie over the window
                    .when(!open, |this| this.tooltip("friends-add"))
                    .selected(open)
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, window, cx| match open {
                        true => this.close(cx),
                        false => this.open(window, cx),
                    })),
            )
    }

    /// The window that adds a friend. It floats under its button, so the friends stay where they are: a
    /// line to type in, why a request was not sent, and the listener's own name for a friend to add.
    fn composer(
        &self,
        own: &str,
        top: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let offers = self.suggestions(cx);
        let bare = offers.is_empty();
        let offers = div()
            .id("friends-suggestions")
            .when(!bare, |this| {
                this.role(Role::ListBox)
                    .aria_label(t!("friends-suggestions"))
            })
            .flex()
            .flex_col()
            .px_2()
            .pb_2()
            .children(offers);
        let offers = self.unfold.wrap(offers, bare, window, cx);
        let written = !self.field.read(cx).text().trim().is_empty();
        let busy = self.friends.read(cx).adding();
        let copied = own.to_owned();
        let button = self.button.clone();
        // the corners run around the round button at the same distance as the edges
        let control = theme.metrics.control;
        let inset = (theme.metrics.list_row - control) / 2.;
        let radius = match theme.radius == Pixels::ZERO {
            true => Pixels::ZERO,
            false => theme.capsule(control) + inset + EDGE,
        };
        let window = div()
            .id("friends-adding")
            .role(Role::Dialog)
            .aria_label(t!("friends-add"))
            .key_context(format!("{FORM_CONTEXT} {SUGGEST_CONTEXT}").as_str())
            .on_action(cx.listener(|this, _: &Submit, _, cx| {
                cx.stop_propagation();
                // the suggestion may be gone since the arrow keys reached it
                let offers = this.offers(cx);
                match this.pick.clone().filter(|name| offers.contains(name)) {
                    Some(name) => this.choose(&name, cx),
                    None => this.add(cx),
                }
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.walk(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.walk(-1, cx)))
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                cx.stop_propagation();
                if this.offers(cx).is_empty() {
                    return this.close(cx);
                }
                this.offering = false;
                this.pick = None;
                cx.notify();
            }))
            // the button that opened it closes it by itself
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if !button.get().contains(&event.position) {
                    this.close(cx);
                }
            }))
            .occlude()
            .bg(popover_fill(cx))
            .text_color(theme.popover_foreground)
            .smooth(radius)
            .border(EDGE)
            .border_color(theme.border)
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pr(inset)
                    .child(div().flex_1().min_w_0().child(self.field.clone()))
                    .child(
                        Button::new("friends-send")
                            .primary()
                            .icon("icons/plus.svg")
                            .tooltip("friends-send")
                            .size(control)
                            .px_0()
                            .disabled(!written || busy)
                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                    ),
            )
            .child(offers)
            .children(self.problem(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().child(ClippedText::new(
                        "own-name",
                        t!("friends-own-name", name = own),
                    )))
                    .child(
                        Button::new("friends-copy-name")
                            .ghost()
                            .small()
                            .icon("icons/copy.svg")
                            .tint(theme.muted_foreground)
                            .tooltip("friends-copy-name")
                            .on_click(move |_, _, cx| {
                                copy_text(copied.clone(), "toast-name-copied", cx)
                            }),
                    ),
            )
            .rising("friends-adding-rise");
        // the entrance filters what it holds, which would drop the blur behind the window
        let frosted = div()
            .relative()
            .when(blurring(cx), |this| {
                this.frost_under(radius, "friends-adding-frost")
            })
            .child(window);
        deferred(
            div()
                .absolute()
                .top(top)
                .mt_1()
                .left_2()
                .right_2()
                .child(Linger::new("friends-adding-linger", frosted)),
        )
    }

    /// A row for everyone suggested for what is typed. A click asks them to be a friend.
    fn suggestions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = *cx.theme();
        let friends = self.friends.read(cx);
        let shown = friends.suggested(&self.typed).filter(|_| self.offering);
        let people: Vec<Person> = shown.cloned().collect();
        let count = people.len();
        let rows = people.into_iter().enumerate().map(|(index, person)| {
            let picked = self.pick.as_ref() == Some(&person.name);
            let status = (!person.status.is_empty()).then(|| status(&person, cx));
            let name = person.name.clone();
            jam::panel_row(SharedString::from(format!("suggested-{name}")), cx)
                .role(Role::ListBoxOption)
                .aria_label(name.clone())
                .aria_position_in_set(index + 1)
                .aria_size_of_set(count)
                .aria_selected(picked)
                .when(picked, |this| {
                    this.aria_active_descendant().bg(theme.secondary_hover)
                })
                .gap_3()
                .cursor_pointer()
                .child(face(self.friends.read(cx), &person, cx))
                .child(Self::naming(&person, status, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(&name, cx)))
                .glowed(theme.secondary_hover)
                .into_any_element()
        });
        rows.collect()
    }

    /// Why the last request was not sent, until the listener types on.
    fn problem(&self, cx: &App) -> Option<impl IntoElement> {
        let theme = cx.theme();
        let text = i18n::lookup(self.friends.read(cx).problem()?, None);
        let size = theme.text(Text::Body);
        let line = theme.text(Text::Label) * LEADING;
        Some(
            div()
                .id("friends-problem")
                .role(Role::Status)
                .aria_label(text.clone())
                .flex()
                .items_start()
                .gap_2()
                .px_4()
                .pb_4()
                .text_size(theme.text(Text::Label))
                .line_height(line)
                .child(
                    // a text of several lines keeps the icon beside its first one
                    div().flex().flex_none().items_center().h(line).child(
                        svg()
                            .path(icons::path("icons/circle-alert.svg"))
                            .size(size)
                            .text_color(theme.status_error),
                    ),
                )
                .child(div().flex_1().min_w_0().child(text)),
        )
    }

    /// The row of someone in the requests, which `spoken` describes, with `buttons` at its end.
    fn request(
        &self,
        part: &'static str,
        person: &Person,
        spoken: SharedString,
        (index, count): (usize, usize),
        buttons: impl IntoIterator<Item = Button>,
        cx: &App,
    ) -> AnyElement {
        jam::panel_row(SharedString::from(format!("{part}-{}", person.name)), cx)
            .role(Role::ListItem)
            .aria_label(spoken)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .h(cx.theme().metrics.list_row)
            .gap_3()
            .child(face(self.friends.read(cx), person, cx))
            .child(Self::naming(person, None, cx))
            .child(answers(buttons))
            .glowed(cx.theme().secondary_hover)
            .into_any_element()
    }

    /// Those who want to be friends with the listener.
    fn asking(&self, cx: &App) -> Vec<AnyElement> {
        let asking = self.asking.rows.rows();
        let count = asking.len();
        let rows = asking.iter().enumerate().map(|(index, (person, _))| {
            let accept = self.answer(("friend-accept", index), person, State::accept, cx);
            let decline = self.answer(("friend-decline", index), person, State::remove, cx);
            self.request(
                "request",
                person,
                format!("{} {}", person.name, t!("friends-asks")).into(),
                (index, count),
                [
                    accept
                        .primary()
                        .icon("icons/check.svg")
                        .tooltip("friends-accept"),
                    refusing(decline, "friends-decline"),
                ],
                cx,
            )
        });
        rows.collect()
    }

    /// Those the listener asked, who are yet to answer.
    fn asked(&self, cx: &App) -> Vec<AnyElement> {
        let asked = self.asked.rows.rows();
        let count = asked.len();
        let rows = asked.iter().enumerate().map(|(index, (person, _))| {
            let take_back = self.answer(("friend-take-back", index), person, State::remove, cx);
            self.request(
                "asked",
                person,
                person.name.clone().into(),
                (index, count),
                [refusing(take_back, "friends-take-back")],
                cx,
            )
        });
        rows.collect()
    }

    /// A button that runs `run` on `person`, unless something is being asked about them already.
    fn answer(&self, id: (&'static str, usize), person: &Person, run: Run, cx: &App) -> Button {
        let (friends, name) = (self.friends.clone(), person.name.clone());
        Button::new(id)
            .small()
            .disabled(friends.read(cx).changing(&name))
            .on_click(move |_, _, cx| friends.update(cx, |friends, cx| run(friends, &name, cx)))
    }

    /// Makes the empty `row` that of a friend: a click opens their card and a right click their menu.
    /// `id` is the one [`Self::opening`] gets.
    fn row(
        &self,
        row: Stateful<Div>,
        person: &Person,
        spoken: SharedString,
        id: SharedString,
        (index, count): (usize, usize),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (clicked, pressed) = (person.clone(), person.clone());
        row.role(Role::ListItem)
            .aria_label(spoken)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .aria_expanded(self.opened_by(&id))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_card(&clicked, &id, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_menu(&pressed, event.position, None, cx);
                }),
            )
    }

    /// Takes in who belongs in the panel now: whoever invites the listener to a Session first among
    /// the friends, then those who listen, then the others.
    fn gather(&mut self, cx: &App) {
        let circle = self.friends.read(cx).circle();
        let mut friends = circle.friends.clone();
        friends.sort_by_key(|friend| {
            (
                !(circle.invites.iter()).any(|invite| invite.person.name == friend.person.name),
                self.shown(&friend.person.name).is_none(),
            )
        });
        let named = |person: &Person| (SharedString::from(person.name.clone()), person.clone());
        // the panel's title names whatever stands first in it
        self.asking.show(false, circle.asking.iter().map(named));
        self.people.show(
            !circle.asking.is_empty(),
            (friends.into_iter()).map(|friend| (friend.person.name.clone().into(), friend)),
        );
        self.asked.show(true, circle.asked.iter().map(named));
        match self.friends.read(cx).feed() {
            Some(feed) => {
                let echoes = self.echoes(feed);
                self.echoes.show(true, echoes);
            }
            // another account may have signed in while the panel was closed
            None => self.echoes = Section::default(),
        }
    }

    /// Loads the banners of the first [`PREPARED`] friends ahead, so their cards open with them.
    fn prepare(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.friends.read(cx);
        let friends = state.circle().friends.iter();
        let banners = friends.filter_map(|friend| card::small_banner(state, friend));
        let banners: Vec<_> = banners.take(PREPARED).collect();
        for banner in banners {
            Panorama::prepare(&banner, window, cx);
        }
    }

    /// The rows of the friends. Under the name stands the invitation, the song or their status. All of
    /// a row opens the card, where the song leads to its album.
    fn people(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = *cx.theme();
        let invites = self.friends.read(cx).circle().invites.clone();
        let friends = self.people.rows.rows();
        let count = friends.len();
        let mut rows = Vec::new();
        for (index, (friend, held)) in friends.iter().enumerate() {
            let person = &friend.person;
            let inviting = invites
                .iter()
                .any(|invite| invite.person.name == person.name);
            // whoever is no friend any more leaves with what they played last
            let now = match held {
                true => self.shown(&person.name),
                false => friend.now.as_ref(),
            };
            let song = now.map(|now| &now.song);
            let listens = song.map(|song| {
                t!(
                    "friends-listens",
                    name = person.name.as_str(),
                    song = song.name.as_str(),
                    artist = song
                        .artists
                        .first()
                        .map_or("", |artist| artist.name.as_str())
                )
            });
            let spoken = match inviting {
                true => format!("{} {}", person.name, t!("friends-invites-you")).into(),
                false => listens.unwrap_or_else(|| person.name.clone().into()),
            };
            let beneath = match (inviting, song) {
                (true, _) => {
                    ClippedText::new("beneath", t!("friends-invitation")).into_any_element()
                }
                (false, Some(song)) => {
                    ClippedText::new("beneath", song.name.clone()).into_any_element()
                }
                (false, None) => status(person, cx),
            };
            let quiet = !inviting && song.is_none() && person.status.is_empty();
            let beneath = (!quiet).then_some(beneath);
            let pictured = div()
                .relative()
                .flex_none()
                .child(face(self.friends.read(cx), person, cx))
                .children(song.map(|song| stamp(song.cover.clone(), window, cx)));
            let naming = Self::naming(person, beneath, cx);
            let id = SharedString::from(format!("friend-{}", person.name));
            let row = jam::panel_row(id.clone(), cx);
            let row = self
                .row(row, person, spoken, id.clone(), (index, count), cx)
                .relative()
                .h(theme.metrics.list_row)
                .gap_3()
                .child(pictured);
            let row = match inviting {
                true => {
                    let join = self.answer(("friend-join", index), person, State::join, cx);
                    let dismiss =
                        self.answer(("friend-dismiss", index), person, State::dismiss, cx);
                    row.child(naming).child(answers([
                        join.primary().label(t!("friends-join")),
                        refusing(dismiss, "friends-not-now"),
                    ]))
                }
                false => row.child(naming),
            };
            let chosen = self.opened_by(&id);
            let row = row.when(chosen, |this| this.bg(theme.secondary_hover));
            rows.push(self.opening(id, row.glowed(theme.secondary_hover)));
        }
        rows
    }

    /// Draws `row` and remembers where it stands under `id`, for the card that opens beside it.
    fn opening(&self, id: SharedString, row: impl IntoElement) -> AnyElement {
        let rows = self.rows.clone();
        div()
            .on_children_prepainted(move |bounds, window, _| {
                if let Some(bounds) = bounds.first() {
                    let shown = bounds.intersect(&window.content_mask().bounds);
                    rows.borrow_mut().insert(id.clone(), shown);
                }
            })
            .child(row)
            .into_any_element()
    }

    /// Makes `row` a link to the album of `song`, called `name`.
    fn leading(&self, row: Stateful<Div>, name: SharedString, song: &SongRef) -> Stateful<Div> {
        let (opened, rested) = (self.finder.clone(), self.finder.clone());
        let (pressed, under) = (song.clone(), song.clone());
        row.role(Role::Link)
            .aria_label(name)
            .cursor_pointer()
            .on_hover(move |resting, _, cx| {
                rested.update(cx, |finder, cx| finder.rest(&under, *resting, cx));
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                opened.update(cx, |finder, cx| finder.open(&pressed, cx));
            })
    }

    /// The name of `person`, with `beneath` in small letters under it.
    fn naming(person: &Person, beneath: Option<AnyElement>, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        div()
            // a hover changes the layout only of what has an id
            .id("naming")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .min_w_0()
                    .child(ClippedText::new("name", person.name.clone())),
            )
            .when_some(beneath, |this, beneath| {
                this.child(
                    div()
                        .min_w_0()
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.muted_foreground)
                        .child(beneath),
                )
            })
    }

    /// Opens the menu of `person` at `at`. It leads to their card, which opens beside the row called
    /// `row`, unless that is `None` because a click on the row does so already.
    fn open_menu(
        &mut self,
        person: &Person,
        at: Point<Pixels>,
        row: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.close_card(cx);
        self.menu = Some(Pressed {
            person: person.clone(),
            at,
            row,
        });
        cx.notify();
    }

    /// The menu of the friend it was opened on.
    fn menu(&self, cx: &mut Context<Self>) -> Option<Popup> {
        let Pressed { person, at, row } = self.menu.clone()?;
        let page = person
            .open
            .then(|| self.friends.read(cx).member())
            .flatten()
            .map(|member| member.page_of(&person.name));
        let card = row.map(|row| {
            let person = person.clone();
            MenuItem::new("friend-card", t!("friends-profile"))
                .icon("icons/user-round.svg")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_card(&person, &row, None, window, cx);
                }))
        });
        let friends = self.friends.clone();
        let name = person.name;
        let state = self.friends.read(cx);
        let invited = state.invited(&name);
        let label = match invited {
            true => t!("friends-invited"),
            false => t!("friends-invite"),
        };
        let invite = state.can_invite(&name).then(|| {
            MenuItem::new("friend-invite", label)
                .icon(match invited {
                    true => "icons/check.svg",
                    false => "icons/users-round-collaboration.svg",
                })
                .when(invited || state.changing(&name), MenuItem::disabled)
                .on_click({
                    let (friends, name) = (friends.clone(), name.clone());
                    move |_, _, cx| friends.update(cx, |friends, cx| friends.invite(&name, cx))
                })
        });
        let menu = Menu::new("friend-menu")
            .name(name.clone())
            .items(card)
            .items(invite)
            .items(page.map(|page| {
                MenuItem::new("friend-page", t!("friends-page"))
                    .icon("icons/external-link.svg")
                    .on_click(move |_, _, cx| cx.open_url(&page))
            }))
            .item(
                MenuItem::new("friend-remove", t!("friends-remove"))
                    .icon("icons/user-round-minus.svg")
                    .on_click(move |_, _, cx| {
                        let (friends, removed) = (friends.clone(), name.clone());
                        Confirm::ask(
                            Kind::Friend(name.clone().into()),
                            move |cx| {
                                friends.update(cx, |friends, cx| friends.remove(&removed, cx))
                            },
                            cx,
                        );
                    }),
            );
        Some(Popup::new(at, menu).on_close(cx.listener(|this, _, _, cx| {
            this.menu = None;
            cx.notify();
        })))
    }
}

impl Render for Friends {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        // focus left on a field that is no longer drawn reaches no shortcut
        if !self.adding && self.field.read(cx).focus_handle(cx).is_focused(window) {
            window.defer(cx, FocusFallback::release);
        }
        let state = self.friends.read(cx);
        let signed_in = state.member().is_some();
        // the panel's title names whatever stands first in it
        let requested = !state.circle().asking.is_empty();
        let title = match requested {
            true => t!("friends-asking"),
            false => t!("friends-title"),
        };
        let header = snapped(theme.metrics.header, window);
        let root = div()
            .id("friends")
            .role(Role::Complementary)
            .aria_label(t!("friends-title"))
            .flex()
            .flex_col()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(header)
                    .gap_2()
                    // The title starts where the queue's section labels do.
                    .pl_4()
                    .pr_2()
                    .child(div().flex_1().min_w_0().child(Label::new(title).eyebrow()))
                    .when(signed_in, |this| this.child(self.adder(cx))),
            );

        let state = self.friends.read(cx);
        let Some(own) = state.member().map(|member| member.name.clone()) else {
            return root.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        Label::new(t!("friends-signed-out"))
                            .vacant()
                            .spoken("friends-signed-out"),
                    )
                    .child(
                        Button::new("friends-sign-in")
                            .primary()
                            .small()
                            .label(t!("settings-provider-sign-in"))
                            .on_click(|_, _, cx| {
                                navigate(Destination::Settings(SettingsPage::Providers), cx)
                            }),
                    ),
            );
        };
        let circle = state.circle().clone();
        let reading = state.state();
        let nobody =
            circle.friends.is_empty() && circle.asking.is_empty() && circle.asked.is_empty();
        let vacancy = match reading {
            FriendsState::Failed => Some(t!("friends-failed")),
            FriendsState::Ready if nobody => Some(t!("friends-empty")),
            FriendsState::Loading | FriendsState::Ready => None,
        };
        let first = reading == FriendsState::Ready && !self.adding;
        // before the card and the rows, so both show the same song
        self.release(window, cx);
        match reading {
            // the first rows read of an account stand in place at once
            FriendsState::Loading => {
                self.asking = Section::default();
                self.people = Section::default();
                self.asked = Section::default();
                self.echoes = Section::default();
            }
            FriendsState::Ready | FriendsState::Failed => self.gather(cx),
        }
        let root = root
            .when(self.adding, |this| {
                this.child(self.composer(&own, header, window, cx))
            })
            .children(self.menu(cx))
            .children(self.card(window, cx));
        self.prepare(window, cx);
        // a row that is gone keeps no place
        self.rows.borrow_mut().clear();
        let (asking, people, asked) = (self.asking(cx), self.people(window, cx), self.asked(cx));
        let asking = (self.asking).drawn("friends-asking", "friends-asking", asking, window, cx);
        let people = (self.people).drawn("friends-people", "friends-title", people, window, cx);
        let asked = (self.asked).drawn("friends-asked", "friends-asked", asked, window, cx);
        let open = Sonora::global(cx).settings.read(cx).friends_feed_open();
        if !self.unroll.follow(open, window, cx) {
            // the rows stand in place when the section opens again
            self.echoes.rows = Folds::default();
        }
        let echoes = self.feed(window, cx);
        let toggle = (self.feed_toggle(cx), &self.unroll);
        let echoes = (self.echoes).headed(
            "friends-feed",
            "friends-past",
            Some(toggle),
            echoes,
            window,
            cx,
        );
        // the last row folds up before the panel says that it is empty
        let bare = asking.is_none() && people.is_none() && asked.is_none();
        if let Some(vacancy) = vacancy.filter(|_| bare) {
            return root.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(Label::new(vacancy).vacant().status("friends-vacancy"))
                    .when(first, |this| {
                        this.child(
                            Button::new("friends-add-first")
                                .primary()
                                .small()
                                .label(t!("friends-add"))
                                .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
                        )
                    }),
            );
        }

        let fade = cx.theme().metrics.inset;
        let bottom = super::Chrome::bottom(cx);
        root.child(
            div().relative().flex_1().min_h_0().child(
                Scroller::new("friends-rows", &self.scrollbar)
                    .bottom_inset(bottom)
                    .fade_scrolled(fade)
                    // a translucent player bar lets the rows pass under it instead
                    .when(bottom == Pixels::ZERO, |this| this.fade_remaining(fade))
                    .when(super::PlayerBar::floating(window, cx), |this| {
                        this.fade_bottom(fade)
                    })
                    .size_full()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p_2()
                            .pt_0()
                            .children(asking)
                            .children(people)
                            .children(asked)
                            .children(echoes),
                    ),
            ),
        )
    }
}

/// The friend whose menu is open, and where.
#[derive(Clone)]
struct Pressed {
    person: Person,
    at: Point<Pixels>,
    /// The id of the row beside which the menu opens their card.
    row: Option<SharedString>,
}

/// The rows of one kind under what they are, which fold as they come and go.
struct Section<T> {
    title: Folds<()>,
    rows: Folds<T>,
}

impl<T> Default for Section<T> {
    fn default() -> Self {
        Self {
            title: Folds::default(),
            rows: Folds::default(),
        }
    }
}

impl<T: Clone> Section<T> {
    /// Takes in the rows by their keys, under a title if it is `titled` and has any.
    fn show(&mut self, titled: bool, rows: impl IntoIterator<Item = (SharedString, T)>) {
        self.rows.show(rows);
        let held = self.rows.rows().iter().any(|(_, held)| *held);
        let title = (titled && held).then(|| ("title".into(), ()));
        self.title.show(title);
    }

    /// The section with `rows` drawn for its rows, which screen readers hear as a list with the name
    /// under the Fluent key `name`.
    fn drawn(
        &mut self,
        id: &'static str,
        name: &'static str,
        rows: Vec<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> Option<impl IntoElement + use<T>> {
        self.headed(id, name, None, rows, window, cx)
    }

    /// [`Self::drawn`] with a title in place of the plain name that opens and closes the rows.
    fn headed(
        &mut self,
        id: &'static str,
        name: &'static str,
        toggle: Option<(AnyElement, &Unroll)>,
        rows: Vec<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> Option<impl IntoElement + use<T>> {
        let name = i18n::lookup(name, None);
        let (title, unroll) = match toggle {
            Some((title, unroll)) => (title, Some(unroll)),
            None => (Label::new(name.clone()).eyebrow().into_any_element(), None),
        };
        let titles = self
            .title
            .rows()
            .into_iter()
            .zip([title])
            .map(|(_, title)| {
                div()
                    .id(SharedString::from(format!("{id}-title")))
                    .role(Role::Heading)
                    .aria_label(name.clone())
                    .px_2()
                    .pt_3()
                    .pb_1()
                    .child(title)
                    .into_any_element()
            });
        let title = self.title.fold(titles, window, cx);
        // each row brings the space below it, the same as in the left sidebar
        let rows = (rows.into_iter()).map(|row| div().pb_1().child(row).into_any_element());
        let rows = self.rows.fold(rows, window, cx);
        if title.is_empty() && rows.is_empty() {
            return None;
        }
        let list = div()
            .id(id)
            .role(Role::List)
            .aria_label(name)
            .flex()
            .flex_col()
            .flex_none()
            .children(rows);
        let list = match unroll {
            Some(unroll) => unroll.wrap(list, window).into_any_element(),
            None => list.into_any_element(),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .children(title)
                .child(list),
        )
    }
}

/// The ground a status stands on, as wide as its text, which tells it from a song and from what a
/// person wrote about themselves.
fn plate(cx: &App) -> Div {
    div()
        .flex()
        .self_start()
        .max_w_full()
        .min_w_0()
        .bg(cx.theme().control)
}

/// The status of `person` on its ground, for the line under their name.
fn status(person: &Person, cx: &App) -> AnyElement {
    div()
        .flex()
        .pt_0p5()
        .child(
            plate(cx)
                .px_2()
                .rounded_full()
                .text_color(cx.theme().foreground)
                .child(
                    div()
                        .min_w_0()
                        .child(ClippedText::new("beneath", person.status.clone())),
                ),
        )
        .into_any_element()
}

/// The round picture of `person`, one of `friends`, or the face their name picks.
pub(super) fn face(friends: &State, person: &Person, cx: &App) -> AnyElement {
    face_sized(friends, person, cx.theme().metrics.control * FACE)
}

/// [`face`] at another size.
fn face_sized(friends: &State, person: &Person, size: Pixels) -> AnyElement {
    let picture = person
        .face
        .as_ref()
        .and_then(|face| Some(friends.member()?.face(face)));
    Avatar::person(person.name.clone(), picture)
        .size(size)
        .into_any_element()
}

/// The buttons at the end of a row.
fn answers(buttons: impl IntoIterator<Item = Button>) -> Div {
    div().flex().flex_none().gap_2().children(buttons)
}

/// The button at the end of a row that turns someone away, named by the Fluent key `tooltip`.
fn refusing(button: Button, tooltip: &'static str) -> Button {
    button.secondary().icon("icons/x.svg").tooltip(tooltip)
}

/// Whether two reads name one song. Its cover may be found only after it began.
fn same(one: &FriendSong, other: &FriendSong) -> bool {
    let (one, other) = (&one.song, &other.song);
    one.name == other.name && one.artists == other.artists
}

/// How large [`stamp`] draws a cover.
fn stamp_size(window: &Window, cx: &App) -> Pixels {
    snapped(cx.theme().metrics.control * FACE * COVER, window)
}

/// The cover of the song someone plays, on the bottom right corner of their picture, in a ring of the
/// panel's colour. The picture's box has to be `relative`.
fn stamp(cover: Option<String>, window: &Window, cx: &App) -> Div {
    let size = stamp_size(window, cx);
    let radius = cx.theme().radius * COVER_CORNER;
    let cover = Artwork::new(cover).size(size).corner_radius(radius);
    cornered(cover, size, radius, window, cx)
}

/// Puts `picture`, which is `size` large with corners of `radius`, where [`stamp`] says.
fn cornered(
    picture: impl IntoElement,
    size: Pixels,
    radius: Pixels,
    window: &Window,
    cx: &App,
) -> Div {
    let ring = snapped(COVER_RING, window);
    let reach = -(snapped(size * COVER_REACH, window) + ring);
    div()
        .absolute()
        .right(reach)
        .bottom(reach)
        .p(ring)
        .bg(cx.theme().sidebar)
        .rounded(radius + ring)
        .child(picture)
}
