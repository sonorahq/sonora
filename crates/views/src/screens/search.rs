mod results;
mod walk;

use std::cell::Cell;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, Pixels, Point, Render, ScrollHandle, SharedString, WeakEntity, Window, div,
};
use i18n::t;
use input::{OpenSearch, SEARCH_CONTEXT, SearchQueue};
use music::{Album, Playlist, SavedArtist, Station, Track};
use router::Destination;
use state::{
    AlbumHit, AppSettings, ArtistHit, Genres, Hit, Listed, Network, Picked as _, Playback,
    PlaylistHit, Search, Slot, Sonora,
};
use ui::ActiveTheme as _;
use ui::Input;
use ui::{
    Activate, Button, Card, Cascade, Deselect, Dismiss, Dropdown, FocusFallback, Label, Popup,
    Scrollbar, SelectLeft, SelectNext, SelectPrevious, SelectRight, Submit, Unfold, smoothstep,
};

use crate::chrome::panels::{self, Look};
use crate::chrome::{Chrome, head_fade};
use crate::shared::hits::{HitActions as _, HitCard as _};
use crate::shared::menus::{Item, ItemMenu};
use crate::shared::page::Page;
use crate::shared::shelves::{self, PagedHead};
use crate::shared::station_menu::station_menu;
use crate::shared::tracks::{PlaybackStatus, playback_status};
use crate::shared::trouble;
use walk::{Walk, Way};

/// How far a page scrolls until the shade behind the field is whole.
const SHADED: Pixels = gpui::px(30.);
/// How many entries of the search history the panel lists.
const PAST: usize = 8;
/// How many songs the panel suggests.
const SUGGESTED: usize = 6;
/// How many placeholder rows stand in while the first suggestions load.
const SUGGESTED_WAITING: usize = 3;

type Play = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone)]
enum HitMenu {
    Song(Box<Track>),
    Album(AlbumHit),
    Playlist(PlaylistHit),
    Artist(ArtistHit),
    Radio(Listed),
    Station(Box<Station>),
}

impl HitMenu {
    /// The menu target of `hit`. A radio station has one only while it is still listed, since
    /// its menu changes and removes it.
    fn of(hit: &Hit, cx: &App) -> Option<Self> {
        match hit {
            Hit::Radio(station) => Sonora::global(cx)
                .radio_stations
                .read(cx)
                .of(&station.track())
                .cloned()
                .map(Self::Radio),
            Hit::Station(station) => Some(Self::Station(station.clone())),
            Hit::Song(track) => Some(Self::Song(track.clone())),
            Hit::Album(album) => Some(Self::Album(album.clone())),
            Hit::Playlist(list) => Some(Self::Playlist(list.clone())),
            Hit::Artist(artist) if artist.id.is_some() => Some(Self::Artist(artist.clone())),
            Hit::Artist(_) | Hit::Account(_) => None,
        }
    }
}

/// One row of the panel under the search field: something chosen out of an earlier search while
/// the field is empty, a suggested hit of any kind while something is typed.
#[derive(Clone)]
enum Offer {
    Recent(Box<Hit>),
    Link(String),
    Hit(Box<Hit>),
}

impl Offer {
    /// What tells one row from another when the suggestions fill in under it.
    fn key(&self) -> String {
        match self {
            Offer::Recent(hit) => format!("recent:{}", hit.key()),
            Offer::Link(query) => format!("link:{query}"),
            Offer::Hit(hit) => hit.key(),
        }
    }
}

/// The search page and its shared field. Typing asks `suggestions` for the panel under the
/// field, and submitting asks `search` for the full results and opens the page.
pub(crate) struct SearchView {
    input: Entity<Input>,
    search: Entity<Search>,
    suggestions: Entity<Search>,
    /// The text the field last held, so a change of caret or selection is not taken for typing.
    typed: String,
    /// Whether the panel under the field is put away. Opening the page, Escape, a submit and the
    /// field losing the keyboard put it away, unless a context menu takes the keyboard while it
    /// is open. A click in the field or typing brings it back.
    dismissed: bool,
    /// The panel row the arrow keys are on.
    pick: Option<usize>,
    /// The `key` of the row `pick` is on, so the pick stays with it as the suggestions reorder.
    picked: Option<String>,
    /// The panel's rows surfacing one after another as the suggestions come in.
    cascade: Cascade,
    /// The panel's box, stretching to fit as rows come and go.
    unfold: Unfold,
    /// Where the arrow keys stand in the results, and the `key` of the hit there, so they stay with
    /// it as more hits land.
    walk: Walk,
    stood: Option<String>,
    /// The query the results on show answer, so a new one starts at the top.
    answered: String,
    genres: Entity<Genres>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    results: Entity<Scrollbar>,
    browsing: Entity<Scrollbar>,
    track_menu: ItemMenu,
    context_menu: Option<(HitMenu, Point<Pixels>)>,
    focus: FocusHandle,
}

/// Where a result row stands in its list, which screen readers announce, and whether the
/// keyboard cursor is on it.
#[derive(Clone, Copy)]
struct ListSeat {
    index: usize,
    total: usize,
    chosen: bool,
}

impl ListSeat {
    fn new(index: usize, total: usize, chosen: bool) -> Self {
        Self {
            index,
            total,
            chosen,
        }
    }
}

impl SearchView {
    pub(crate) fn new(
        search: Entity<Search>,
        suggestions: Entity<Search>,
        genres: Entity<Genres>,
        playback: Entity<Playback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&genres, |_, _, cx| cx.notify()).detach();
        let settings = Sonora::global(cx).settings.clone();
        let centered = search_in_bar(settings.read(cx));
        let input = cx.new(|cx| {
            let input = Input::new("search-placeholder", cx)
                .name("common-search")
                .icon("icons/search.svg")
                .clearable();
            match centered {
                true => input.compact(),
                false => input,
            }
        });
        let placed = Cell::new(centered);
        cx.observe(&settings, move |this, settings, cx| {
            let centered = search_in_bar(settings.read(cx));
            if placed.replace(centered) != centered {
                this.input.update(cx, |input, cx| {
                    input.set_compact(centered, cx);
                });
                cx.notify();
            }
        })
        .detach();

        cx.observe(&input, |this, input, cx| {
            let query = input.read(cx).text().to_owned();
            if query == this.typed {
                return;
            }
            this.typed = query.clone();
            this.dismissed = false;
            this.pick = None;
            this.suggestions
                .update(cx, |suggestions, cx| suggestions.ask(&query, cx));
            // An emptied field goes back to browsing rather than keeping the last results.
            if query.trim().is_empty() {
                this.search.update(cx, |search, cx| search.ask("", cx));
            }
            cx.notify();
        })
        .detach();
        cx.observe(&suggestions, |this, _, cx| {
            this.keep_pick(cx);
            cx.notify();
        })
        .detach();
        let field = input.read(cx).focus_handle(cx);
        cx.on_focus(&field, window, |this, _, cx| {
            this.pick = None;
            cx.notify();
        })
        .detach();
        cx.on_blur(&field, window, |this, _, cx| {
            // A submenu's search takes the keyboard while it is open and gives it back after.
            if this.context_menu.is_some() {
                return;
            }
            this.dismissed = true;
            cx.notify();
        })
        .detach();

        cx.observe(&search, |this, search, cx| {
            let query = search.read(cx).query();
            match query == this.answered {
                true => this.keep_walk(cx),
                false => {
                    this.answered = query.to_owned();
                    this.track_menu.reset(cx);
                    this.context_menu = None;
                    this.walk.leave();
                    this.results.update(cx, |bar, _| bar.place(Pixels::ZERO));
                }
            }
            cx.notify();
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let current_playback = playback_status(&playback, cx);
        cx.observe(&playback, |this, playback, cx| {
            if this.playback_status.changed(&playback, cx) {
                cx.notify();
            }
        })
        .detach();

        let asked = input.read(cx).text().to_owned();
        search.update(cx, |search, cx| search.ask(&asked, cx));

        let me = cx.entity_id();
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));

        Self {
            input,
            search,
            suggestions,
            typed: String::new(),
            dismissed: false,
            pick: None,
            picked: None,
            cascade: Cascade::default(),
            unfold: Unfold::default(),
            walk: Walk::default(),
            stood: None,
            answered: String::new(),
            genres,
            playback,
            playback_status: current_playback,
            results: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(me)),
            browsing: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(me)),
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            context_menu: None,
            focus: cx.focus_handle(),
        }
    }

    /// Puts the keyboard in the field when the page opens and leaves the panel put away. A click
    /// in the field or typing brings it up.
    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissed = true;
        self.pick = None;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Fills the field with `query` and runs the full search for it, as if it had been typed
    /// and submitted here. The quick search hands its query over this way.
    pub(crate) fn search_for(&mut self, query: &str, cx: &mut Context<Self>) {
        self.typed = query.to_owned();
        self.input
            .update(cx, |input, cx| input.set_text(query.to_owned(), cx));
        self.suggestions
            .update(cx, |suggestions, cx| suggestions.ask(query, cx));
        self.run(query, cx);
    }

    /// Moves the keyboard back to the field without opening the panel, for the arrow keys and
    /// Escape coming back up out of the results.
    fn return_to_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// The rows of the panel: what earlier searches ended on while the field is empty, the best
    /// suggested hits once something is typed.
    fn offers(&self, cx: &App) -> Vec<Offer> {
        if self.typed.trim().is_empty() {
            return Hit::recent(cx)
                .into_iter()
                .take(PAST)
                .map(|hit| Offer::Recent(Box::new(hit)))
                .collect();
        }
        let suggestions = self.suggestions.read(cx);
        let mut offers = Vec::new();
        if Sonora::global(cx)
            .links
            .read(cx)
            .recognizes(&self.typed, cx)
        {
            offers.push(Offer::Link(self.typed.trim().to_owned()));
            if suggestions.linked_query().is_none() {
                return offers;
            }
        }
        // a name credited on a song with no account behind it has nowhere to go from a shortcut
        offers.extend(
            suggestions
                .hits()
                .iter()
                .filter(|hit| hit.opens())
                .take(SUGGESTED)
                .map(|hit| Offer::Hit(Box::new(hit.clone()))),
        );
        offers
    }

    /// Whether the panel shows: the field or a context menu opened over the panel has the
    /// keyboard, nothing put the panel away, and it has rows or is still waiting on the first
    /// suggestions.
    fn panel_open(&self, window: &Window, cx: &App) -> bool {
        if self.dismissed || !self.typing(window, cx) && self.context_menu.is_none() {
            return false;
        }
        let waiting = !self.typed.trim().is_empty() && self.suggestions.read(cx).is_loading();
        waiting || !self.offers(cx).is_empty()
    }

    /// Puts the arrow keys on panel row `at` and notes which row that is.
    fn choose(&mut self, at: Option<usize>, cx: &App) {
        self.pick = at;
        self.picked = at.and_then(|at| self.offers(cx).get(at).map(Offer::key));
    }

    /// Keeps the pick on the row it was on after the suggestions changed, or on the same place
    /// when that row is gone.
    fn keep_pick(&mut self, cx: &App) {
        let Some(at) = self.pick else {
            return;
        };
        let offers = self.offers(cx);
        let found = self
            .picked
            .as_ref()
            .and_then(|key| offers.iter().position(|offer| offer.key() == *key));
        let kept = found.or_else(|| offers.len().checked_sub(1).map(|last| at.min(last)));
        self.choose(kept, cx);
    }

    fn close_panel(&mut self, cx: &mut Context<Self>) {
        self.dismissed = true;
        self.pick = None;
        cx.notify();
    }

    /// Searches by the resolved name or lets the full search load the link's metadata. A search by
    /// name never finds an account, so its link is searched as it is.
    fn run(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let suggestions = self.suggestions.read(cx);
        if suggestions.query() == query
            && let Some(name) = suggestions.linked_name().map(str::to_owned)
        {
            self.search_text(&name, cx);
            return;
        }
        self.search_text(&query, cx);
    }

    fn search_text(&mut self, query: &str, cx: &mut Context<Self>) {
        let suggestions = self.suggestions.clone();
        self.search
            .update(cx, |search, cx| search.ask_after(query, &suggestions, cx));
        self.close_panel(cx);
    }

    /// Enter in the field: the panel row the arrow keys are on, or else a full search for what
    /// is typed.
    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self
            .pick
            .filter(|_| self.panel_open(window, cx))
            .and_then(|at| self.offers(cx).into_iter().nth(at));
        match picked {
            Some(offer) => self.take(offer, cx),
            None => {
                let query = self.typed.clone();
                if query.trim().is_empty() {
                    return;
                }
                self.run(&query, cx);
                // Opening the page through the shortcut's action keeps the keyboard in the field.
                if !on_search_page(cx) {
                    window.dispatch_action(Box::new(OpenSearch), cx);
                }
            }
        }
    }

    /// Acts on a panel row. A hit, from the history or suggested, opens the way it does in the
    /// results and moves to the top of the history.
    fn take(&mut self, offer: Offer, cx: &mut Context<Self>) {
        match offer {
            Offer::Link(query) => {
                Sonora::global(cx)
                    .links
                    .clone()
                    .update(cx, |links, cx| links.open(&query, cx));
                self.close_panel(cx);
            }
            Offer::Recent(hit) | Offer::Hit(hit) => {
                self.open_hit(*hit, cx);
                self.close_panel(cx);
            }
        }
    }

    fn forget(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        hit.forget(cx);
        self.pick = None;
        cx.notify();
    }

    /// Escape in the field puts the panel away and lets go of the field in one press. An escape
    /// outside the field goes on to the workspace.
    fn dismiss(&mut self, _: &Dismiss, window: &mut Window, cx: &mut Context<Self>) {
        if !self.typing(window, cx) {
            cx.propagate();
            return;
        }
        self.close_panel(cx);
        self.leave_field(window, cx);
    }

    /// Moves the keyboard from the field to the page after a press started playback, so Space
    /// pauses what it started instead of typing into the query. A press may already have left the
    /// keyboard nowhere, so the page takes it then too. Losing the field puts the panel away.
    fn leave_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match on_search_page(cx) {
            true if self.typing(window, cx) || !self.focus.contains_focused(window, cx) => {
                window.focus(&self.focus, cx)
            }
            false if self.typing(window, cx) => FocusFallback::release(window, cx),
            _ => {}
        }
    }

    fn offer_row(
        &self,
        offer: &Offer,
        at: usize,
        total: usize,
        me: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let chosen = self.pick == Some(at);
        let hit = match offer {
            Offer::Hit(hit) => {
                return self
                    .row(hit, at, ListSeat::new(at, total, chosen), true, me, cx)
                    .hugging()
                    .into_any_element();
            }
            Offer::Link(_) => {
                let label = t!("search-open-link");
                let taken = offer.clone();
                let take = me.clone();
                return Card::new(SharedString::from(offer.key()), label)
                    .hugging()
                    .fallback("icons/search.svg")
                    .press(move |_, _, cx| {
                        cx.stop_propagation();
                        take.update(cx, |this, cx| this.take(taken.clone(), cx))
                            .ok();
                    })
                    .chosen(chosen)
                    .aria_position_in_set(at + 1)
                    .aria_size_of_set(total)
                    .when(chosen, |card| card.aria_active_descendant())
                    .into_any_element();
            }
            Offer::Recent(hit) => hit,
        };
        let theme = *cx.theme();
        let forgotten = (**hit).clone();
        let forget = me.clone();

        self.row(hit, at, ListSeat::new(at, total, chosen), true, me, cx)
            .hugging()
            .collapsed_action(
                Button::new(("search-forget", at))
                    .ghost()
                    .small()
                    .mr_1()
                    .icon("icons/x.svg")
                    .tooltip("search-forget")
                    .tint(theme.muted_foreground)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        forget
                            .update(cx, |this, cx| this.forget(&forgotten, cx))
                            .ok();
                    }),
            )
            .into_any_element()
    }

    /// The panel's rows, with placeholder rows while the first suggestions load. The search
    /// history shows its heading above the rows, while the suggestions name theirs only for
    /// screen readers.
    fn panel_rows(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let offers = self.offers(cx);
        let me = cx.entity().downgrade();
        let recalling = self.typed.trim().is_empty();
        let heading = match recalling {
            true => t!("search-recent"),
            false => t!("search-results"),
        };
        let title = (recalling && !offers.is_empty()).then(|| {
            Label::new(heading.clone())
                .eyebrow()
                .heading("search-recent-heading", 2)
                .px(cx.theme().metrics.pad)
                .pt_1()
                .pb_2()
        });
        let waiting = offers.is_empty().then(|| {
            (0..SUGGESTED_WAITING).map(|at| {
                Card::skeleton(("search-offer-waiting", at))
                    .hugging()
                    .into_any_element()
            })
        });

        // New rows surface one after another and the panel stretches to fit them, the way the
        // quick search fills.
        self.cascade
            .show(offers.iter().map(|offer| SharedString::from(offer.key())));
        let list = div()
            .id("search-offers")
            .role(Role::ListBox)
            .aria_label(heading)
            .flex()
            .flex_col()
            .gap_px()
            // A hit opens and files itself through its own card, so the panel only goes away
            // once a click inside it has landed.
            .on_click(cx.listener(|this, _, _, cx| this.close_panel(cx)))
            .children(waiting.into_iter().flatten())
            .children(offers.iter().enumerate().map(|(at, offer)| {
                let level = self.cascade.level(&offer.key(), window, cx);
                Cascade::surface(self.offer_row(offer, at, offers.len(), &me, cx), level)
            }));
        let body = div().flex().flex_col().children(title).child(list);
        self.unfold.wrap(body, false, window, cx).into_any_element()
    }

    /// The search field with the panel of suggestions under it. Enter runs the full search.
    fn field(&self, window: &Window, cx: &Context<Self>) -> Dropdown {
        let open = self.panel_open(window, cx);
        // A closed panel forgets its rows and height, so the next one unfolds from nothing.
        if !open {
            self.cascade.clear();
            self.unfold.reset();
        }
        let me = cx.entity().downgrade();
        let input = div()
            .w_full()
            // A click in the field asks for the panel. It listens in the capture phase because the
            // field stops the press.
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                if this.dismissed {
                    this.dismissed = false;
                    cx.notify();
                }
            }))
            .child(self.input.clone());

        Dropdown::new("search-field", input)
            .w_full()
            .min_w_0()
            .open(open)
            .around(Card::hug_radius(window, cx))
            // A press on a context menu opened over the panel lands outside it, and the menu's
            // own close decides about the panel then.
            .on_close(move |_, cx| {
                me.update(cx, |this, cx| {
                    if this.context_menu.is_none() {
                        this.close_panel(cx);
                    }
                })
                .ok();
            })
            .when(open, |this| this.child(self.panel_rows(window, cx)))
    }

    /// Draws the shared search input in the title bar with its keyboard controls and suggestions.
    pub(crate) fn title_field(
        &self,
        width: Pixels,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        self.search_actions(cx)
            .w(width)
            .min_w_0()
            .child(self.field(window, cx))
            .children(self.hit_menu(cx))
            .into_any_element()
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel_open(window, cx) {
            if let Some(last) = self.offers(cx).len().checked_sub(1) {
                self.choose(Some(self.pick.map_or(0, |at| (at + 1).min(last))), cx);
                cx.notify();
            }
            return;
        }
        if !on_search_page(cx) || self.search.read(cx).query().trim().is_empty() {
            // With no results to step into, Down asks for the panel the page opened without.
            if self.typing(window, cx) && self.dismissed {
                self.dismissed = false;
                cx.notify();
            }
            return;
        }
        self.go(Way::Down, window, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel_open(window, cx) {
            if let Some(at) = self.pick {
                self.choose(at.checked_sub(1), cx);
                cx.notify();
            }
            return;
        }
        self.go(Way::Up, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Way::Left, window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.go(Way::Right, window, cx);
    }

    fn activate_hit(&mut self, _: &Activate, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(hit) = self.selected_hit(cx) {
            self.open_hit(hit, cx);
        }
    }

    /// Shift+Enter: queues the song under the keyboard, in the suggestions or in the results.
    fn queue_hit(&mut self, _: &SearchQueue, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self
            .pick
            .filter(|_| self.panel_open(window, cx))
            .and_then(|at| self.offers(cx).into_iter().nth(at));
        let hit = match picked {
            Some(Offer::Recent(hit) | Offer::Hit(hit)) => Some(*hit),
            Some(Offer::Link(_)) => None,
            None => self.selected_hit(cx),
        };
        let Some(hit) = hit else {
            return;
        };
        let Hit::Song(track) = &hit else {
            return;
        };
        let track = track.as_ref().clone();
        hit.remember(cx);
        self.playback
            .update(cx, |playback, cx| playback.enqueue(track, cx));
        self.close_panel(cx);
    }

    /// What choosing a hit does: a song or station pauses and resumes when it is the one
    /// loaded and starts otherwise, and anything else opens its page. Either way the hit moves
    /// to the top of the search history.
    fn open_hit(&mut self, hit: Hit, cx: &mut Context<Self>) {
        match hit {
            Hit::Song(_) | Hit::Radio(_) | Hit::Station(_) => hit.toggle(&self.playback, cx),
            Hit::Artist(_) | Hit::Album(_) | Hit::Playlist(_) | Hit::Account(_) => {
                hit.remember(cx);
                hit.open_page(cx);
            }
        }
    }

    fn deselect_hit(&mut self, _: &Deselect, window: &mut Window, cx: &mut Context<Self>) {
        if !self.walk.leave() {
            return;
        }
        self.return_to_field(window, cx);
        cx.notify();
    }

    fn row(
        &self,
        hit: &Hit,
        place: usize,
        seat: ListSeat,
        compact: bool,
        me: &WeakEntity<Self>,
        cx: &App,
    ) -> Card {
        let ListSeat {
            index,
            total,
            chosen,
        } = seat;
        let current = self.current(hit);

        hit.card(place, compact, current, cx)
            .when(hit.opens(), |card| card.press(pressed(hit, me)))
            .when_some(self.transport(hit, me, cx), |card, (playing, play)| {
                card.play(playing, play)
            })
            .when_some(HitMenu::of(hit, cx), |card, target| {
                card.menu(menu(target, me))
            })
            .chosen(chosen)
            // The keyboard cursor stays on the container, so the chosen card claims
            // the active descendant while every card reports its seat in the list.
            .aria_position_in_set(index + 1)
            .aria_size_of_set(total)
            .when(chosen, |card| {
                card.aria_selected(true).aria_active_descendant()
            })
    }

    /// Whether `hit` is the song or station loaded in the player now, playing or paused.
    fn current(&self, hit: &Hit) -> bool {
        hit.plays()
            .is_some_and(|id| Some(id) == self.playback_status.0)
    }

    /// The play button of a hit. Playing from it files the hit in the search history, as opening
    /// it would, and hands the keyboard to the page.
    fn transport(&self, hit: &Hit, me: &WeakEntity<Self>, cx: &App) -> Option<(bool, Play)> {
        let playing = match hit {
            Hit::Song(_) | Hit::Radio(_) => {
                self.current(hit) && self.playback_status.1 == Some(true)
            }
            Hit::Artist(_) | Hit::Album(_) | Hit::Playlist(_) | Hit::Station(_) => {
                self.playback.read(cx).engaged(&hit.origin()?, cx)
            }
            Hit::Account(_) => return None,
        };
        let me = me.clone();
        let hit = hit.clone();
        let play: Play = Box::new(move |_, window, cx| {
            me.update(cx, |this, cx| {
                hit.toggle(&this.playback, cx);
                this.leave_field(window, cx);
            })
            .ok();
        });

        Some((playing, play))
    }

    /// The page search shows in place of its results. Nothing here works without the network,
    /// so the No connection state covers the whole screen the moment it is gone, and a failed
    /// search or a failed browse shows its own reason otherwise. Asking again is the retry,
    /// since neither loader counts a failure as served.
    fn failure(&self, asked: bool, top: Pixels, cx: &Context<Self>) -> Option<AnyElement> {
        if Sonora::global(cx).session.read(cx).local_only() {
            return None;
        }
        let offline = Network::lost(cx);
        let (id, reason, retry) = match asked {
            true => {
                let reason = match offline {
                    true => None,
                    false => Some(self.search.read(cx).error()?.to_owned()),
                };
                let search = self.search.clone();
                let query = search.read(cx).query().to_owned();
                let retry: Box<dyn Fn(&mut App)> = Box::new(move |cx| {
                    search.update(cx, |search, cx| search.ask(&query, cx));
                });
                ("search-lost", reason, retry)
            }
            false => {
                let reason = match offline {
                    true => None,
                    false => Some(self.genres.read(cx).error()?.to_owned()),
                };
                let genres = self.genres.clone();
                let retry: Box<dyn Fn(&mut App)> = Box::new(move |cx| {
                    genres.update(cx, |genres, cx| genres.load(cx));
                });
                ("search-browse-lost", reason, retry)
            }
        };

        Some(
            trouble::lost(
                id,
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| retry(cx),
                cx,
            )
            .size_full()
            .pt(top)
            .pb(Chrome::bottom(cx))
            .into_any_element(),
        )
    }

    /// The provider's genres, which the page shows until something is searched for.
    fn browse(&self, top: Pixels, window: &Window, cx: &Context<Self>) -> AnyElement {
        let pad = cx.theme().metrics.inset;
        let width = Page::content_width(window, pad * 2., cx);
        let genres = self.genres.read(cx).genres();
        let page = Page::new("search-browse", &self.browsing)
            .hold()
            .side(pad)
            .pt(top)
            .pb(pad);
        match genres.is_empty() {
            true => page.into_any_element(),
            false => page
                .child(
                    PagedHead::new("search-browse", t!("search-browse"))
                        .h(shelves::head(window, cx))
                        .mb_3(),
                )
                .child(shelves::plates("genre", genres, width, window, cx))
                .into_any_element(),
        }
    }
}

/// What a press on the card of `hit` does: a song starts its radio and a station tunes in, each
/// handing the keyboard to the page, and anything else opens its page. The hit moves to the top of the search history.
fn pressed(
    hit: &Hit,
    me: &WeakEntity<SearchView>,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let me = me.clone();
    let hit = hit.clone();

    move |_, window, cx| {
        me.update(cx, |this, cx| {
            hit.enter(&this.playback, cx);
            if matches!(hit, Hit::Song(_) | Hit::Radio(_) | Hit::Station(_)) {
                this.leave_field(window, cx);
            }
        })
        .ok();
    }
}

fn menu(
    target: HitMenu,
    me: &WeakEntity<SearchView>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let me = me.clone();

    move |event: &MouseDownEvent, window, cx| {
        window.prevent_default();
        me.update(cx, |this, cx| {
            this.track_menu.reset(cx);
            this.context_menu = Some((target.clone(), event.position));
            cx.notify();
        })
        .ok();
    }
}

fn album_of(hit: &AlbumHit, cx: &App) -> Album {
    Sonora::global(cx)
        .library
        .read(cx)
        .album(&hit.id)
        .cloned()
        .unwrap_or_else(|| Album {
            id: hit.id.clone(),
            name: hit.name.clone(),
            artists: hit.artists.clone(),
            artist_refs: hit.artist_refs.clone(),
            cover: hit.cover.clone(),
            cover_large: hit.cover.clone(),
            ..Default::default()
        })
}

fn playlist_of(hit: &PlaylistHit, cx: &App) -> Playlist {
    Sonora::global(cx)
        .library
        .read(cx)
        .playlist(&hit.id)
        .cloned()
        .unwrap_or_else(|| Playlist {
            id: hit.id.clone(),
            name: hit.name.clone(),
            owner: hit.owner.clone(),
            cover: hit.cover.clone(),
            ..Default::default()
        })
}

fn artist_of(hit: &ArtistHit, cx: &App) -> SavedArtist {
    let id = hit.id.clone().unwrap_or_default();
    Sonora::global(cx)
        .library
        .read(cx)
        .artist(&id)
        .cloned()
        .unwrap_or_else(|| SavedArtist {
            id,
            name: hit.name.clone(),
            cover: hit.cover.clone(),
            ..Default::default()
        })
}

fn cover(hit: &Hit) -> Option<String> {
    match hit {
        Hit::Song(track) => track.cover.as_deref().map(str::to_owned),
        Hit::Artist(artist) => artist.cover.clone(),
        Hit::Album(album) => album.cover.clone(),
        Hit::Playlist(list) => list.cover.clone(),
        Hit::Radio(station) => station.artwork().map(str::to_owned),
        Hit::Station(station) => station.cover.clone(),
        Hit::Account(account) => account.avatar.clone(),
    }
}

impl Focusable for SearchView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SearchView {
    /// Opens a result's context menu in the host of the search field.
    fn hit_menu(&self, cx: &Context<Self>) -> Option<Popup> {
        self.context_menu.as_ref().map(|(target, position)| {
            let menu = match target {
                HitMenu::Song(track) => self.track_menu.for_track(track, cx),
                HitMenu::Album(hit) => Item::Album(album_of(hit, cx)).menu(
                    &self.track_menu,
                    self.playback.clone(),
                    false,
                    cx,
                ),
                HitMenu::Playlist(hit) => Item::Playlist(playlist_of(hit, cx)).menu(
                    &self.track_menu,
                    self.playback.clone(),
                    false,
                    cx,
                ),
                HitMenu::Artist(hit) => Item::Artist(artist_of(hit, cx)).menu(
                    &self.track_menu,
                    self.playback.clone(),
                    false,
                    cx,
                ),
                HitMenu::Radio(listed) => station_menu(listed, cx),
                HitMenu::Station(station) => Item::Station(station.as_ref().clone()).menu(
                    &self.track_menu,
                    self.playback.clone(),
                    false,
                    cx,
                ),
            };

            Popup::new(*position, menu).on_close(cx.listener(|this, _, window, cx| {
                this.context_menu = None;
                // The menu hands the keyboard back to the field before the press that closed it
                // is done, and the panel stays only if the field still holds it after.
                cx.defer_in(window, |this, window, cx| {
                    if !this.typing(window, cx) {
                        this.close_panel(cx);
                    }
                });
                cx.notify();
            }))
        })
    }

    /// Gives the title and page search fields the same keyboard actions.
    fn search_actions(&self, cx: &Context<Self>) -> gpui::Div {
        div()
            .key_context(SEARCH_CONTEXT)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::activate_hit))
            .on_action(cx.listener(Self::queue_hit))
            .on_action(cx.listener(Self::deselect_hit))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::dismiss))
    }
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pad = cx.theme().metrics.inset;
        let asked = !self.search.read(cx).query().trim().is_empty();
        let top = self.head(cx);
        let page = match self.failure(asked, top, cx) {
            Some(failure) => failure,
            None if asked => self.results(top, window, cx),
            None => self.browse(top, window, cx),
        };
        // The field turns into glass and the page's colour comes up behind it once something lies
        // under it.
        let bar = match asked {
            true => &self.results,
            false => &self.browsing,
        };
        let floating = !search_in_bar(Sonora::global(cx).settings.read(cx));
        let shade = match floating {
            true => smoothstep(bar.read(cx).offset() / SHADED),
            false => 0.,
        };
        self.input
            .update(cx, |input, cx| input.set_raised(shade, cx));

        self.search_actions(cx)
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .child(page)
            .when(floating, |this| {
                let field = div()
                    .block_mouse_except_scroll()
                    .child(self.field(window, cx));
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(top)
                        .children(head_fade(top, shade, window, cx))
                        .child(
                            Chrome::sides(pad, window, cx)
                                .pad(div().relative().pt(pad))
                                .child(field),
                        ),
                )
                .children(self.hit_menu(cx))
            })
    }
}

/// Whether a bar holds Search where it draws as the search field, which then leaves the page.
fn search_in_bar(settings: &AppSettings) -> bool {
    let held = settings.panels();
    Slot::ALL.into_iter().any(|slot| {
        held.slot(slot).contains(&state::Item::Search)
            && panels::look(state::Item::Search, slot) != Look::Button
    })
}

fn on_search_page(cx: &App) -> bool {
    router::trail(cx).read(cx).current() == Destination::Search
}
