use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Global, MouseButton,
    Pixels, Render, ScrollHandle, SharedString, SpringConfig, Window, anchored, deferred, div,
    point, px,
};
use i18n::t;
use input::{POWERBAR_CONTEXT, PowerbarDetails, PowerbarQueue};
use music::TrackId;
use router::{Destination, navigate};
use state::{Hit, Origin, Playback, Search, Sonora};
use ui::{
    ActiveTheme as _, Button, Card, Cascade, Dismiss, Input, Kbd, Scrollbar, Scroller, SelectNext,
    SelectPrevious, Spinner, Sprung, Submit, Text, Unfold, blurring, corners, effects, eyebrow,
    popover_fill, snapped, spoken_vacant,
};

use crate::screens::search::hit_card;
use crate::shared::cards::track_status;
use crate::shared::station_menu::tune_all;
use crate::shared::tracks::{PlaybackStatus, playback_status};
use crate::shared::trouble;

/// How many results the powerbar lists, taken from the top of the ranked search.
const MAX_HITS: usize = 8;
/// How far down the room under the title bar the panel hangs, as a share of that room.
const PERCH: f32 = 0.14;
/// How wide the panel is, in covers.
const WIDTH: f32 = 4.6;
/// How tall the results may grow, as a share of the room under the title bar, before they scroll.
const REACH: f32 = 0.56;
/// The panel dropping into place. The little bounce makes it land rather than stop.
const ARRIVE: SpringConfig = ui::spring(0.3, 0.12);
/// The panel lifting away, quicker than it came and with no bounce.
const LEAVE: SpringConfig = ui::spring(0.16, 0.);
/// How far above its place the panel starts its drop.
const DROP: Pixels = px(28.);
/// How small the panel starts, as a share of its size.
const ZOOM: f32 = 0.92;
/// How hard the panel blurs as it starts to arrive.
const BLUR: Pixels = px(18.);
/// How hard the window behind the scrim blurs once the panel is open.
const SCRIM_BLUR: Pixels = px(12.);
/// How much of the page colour the scrim lays over the window.
const SCRIM: f32 = 0.42;
/// How hard the frost under the panel blurs what it covers.
const FROST: Pixels = px(24.);
/// Below this a blur is not worth a layer of its own.
const BLUR_LEAST: Pixels = px(0.05);
/// How close the panel's spring has to come to count as landed.
const REST: f32 = 0.001;
/// How tall the band grows along the top of the results where rows fade out as they scroll away.
const FADE: Pixels = px(24.);

/// A floating quick search over the whole window. It drops in from above with the window
/// blurring away behind it, and its results surface one after another as they arrive.
pub(crate) struct Powerbar {
    open: bool,
    input: Entity<Input>,
    search: Entity<Search>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    hits: Vec<Hit>,
    cursor: Cursor,
    restore: Option<FocusHandle>,
    scroll: ScrollHandle,
    /// The results' scrollbar, which drives `scroll`.
    scrollbar: Entity<Scrollbar>,
    /// How far the panel has arrived, 0 gone and 1 in place. The panel stays drawn while this
    /// springs back to 0 after a close.
    shown: Sprung,
    /// The results' box, stretching to fit as they come and go.
    unfold: Unfold,
    /// The results surfacing one after another as they arrive.
    cascade: Cascade,
}

/// Where the keyboard cursor rests, which is what Enter acts on.
#[derive(Clone, Copy)]
enum Cursor {
    /// On whichever result is first, as the list fills and reorders. Every new query starts here.
    First,
    /// On a result the arrow keys moved to, following it as the list reorders.
    On(usize),
    /// Off the list and in the field, where Enter opens the search page for what is typed.
    Field,
}

/// What the quick search asks of the window around it.
pub(crate) enum PowerbarEvent {
    /// Open the search page with the full results for this query, or as it was left when the
    /// query is empty.
    Search(String),
}

struct Installed(Entity<Powerbar>);
impl Global for Installed {}

impl EventEmitter<PowerbarEvent> for Powerbar {}

impl Powerbar {
    pub fn entity(
        search: Entity<Search>,
        playback: Entity<Playback>,
        cx: &mut App,
    ) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let bar = cx.new(|cx| {
                let current_status = playback_status(&playback, cx);

                let input = cx.new(|cx| {
                    Input::new("search-placeholder", cx)
                        .name("powerbar-title")
                        .icon("icons/search.svg")
                        .bare()
                        .clearable()
                });
                cx.observe(&input, |this: &mut Powerbar, input, cx| {
                    let query = input.read(cx).text().to_owned();
                    // A new query starts the keyboard cursor over, while a caret move or a
                    // selection in the field leaves it where it was.
                    if this.search.read(cx).query() == query.trim() {
                        return;
                    }
                    this.cursor = Cursor::First;
                    this.scrollbar.update(cx, |bar, _| bar.place(Pixels::ZERO));
                    this.search.update(cx, |search, cx| search.ask(&query, cx));
                    // An emptied field goes back to the search history, which no answer brings.
                    if query.trim().is_empty() {
                        this.rebuild_items(cx);
                    }
                    cx.notify();
                })
                .detach();

                cx.observe(&search, |this: &mut Powerbar, _, cx| {
                    this.rebuild_items(cx);
                })
                .detach();

                let history = Sonora::global(cx).search_history.clone();
                cx.observe(&history, |this: &mut Powerbar, _, cx| {
                    this.rebuild_items(cx);
                })
                .detach();

                cx.observe(&playback, |this: &mut Powerbar, playback, cx| {
                    let current = playback_status(&playback, cx);
                    if this.playback_status != current {
                        this.playback_status = current;
                        cx.notify();
                    }
                })
                .detach();

                // An artist or album link in a result navigates on its own, so the panel goes
                // away with any move to another page. Focus stays with the new page.
                cx.observe(&router::trail(cx), |this: &mut Powerbar, _, cx| {
                    if this.open {
                        this.open = false;
                        this.restore = None;
                        cx.notify();
                    }
                })
                .detach();

                let scroll = ScrollHandle::new();
                let me = cx.entity_id();
                let scrollbar = cx.new(|_| Scrollbar::new(scroll.clone()).watching(me));

                Self {
                    open: false,
                    input,
                    search,
                    playback,
                    playback_status: current_status,
                    hits: Vec::new(),
                    cursor: Cursor::First,
                    restore: None,
                    scroll,
                    scrollbar,
                    shown: Sprung::at(0.),
                    unfold: Unfold::default(),
                    cascade: Cascade::default(),
                }
            });
            cx.set_global(Installed(bar));
        }
        cx.global::<Installed>().0.clone()
    }

    pub fn toggle(window: &mut Window, cx: &mut App) {
        let Some(bar) = cx.try_global::<Installed>().map(|i| i.0.clone()) else {
            return;
        };
        bar.update(cx, |this, cx| {
            if this.open {
                this.close(window, cx);
            } else {
                this.show(window, cx);
            }
        });
    }

    /// Opens the panel on an empty query, listing the search history. The previous query is
    /// cleared here rather than on close, so the results stay put while the panel lifts away.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = window.focused(cx);
        self.open = true;
        self.cursor = Cursor::First;
        // Results from the last time stay only for the lift away. Search may have been reset
        // since, sign-outs included, and an empty query does not notify.
        self.hits = recent(cx);
        self.cascade.clear();
        self.unfold.reset();
        self.scrollbar.update(cx, |bar, _| bar.place(Pixels::ZERO));
        self.input.update(cx, |input, cx| {
            input.set_text("", cx);
            input.focus(window, cx);
        });
        self.search.update(cx, |search, cx| search.ask("", cx));
        Sonora::global(cx)
            .search_history
            .clone()
            .update(cx, |history, cx| history.refresh(cx));
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        if let Some(focus) = self.restore.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn rebuild_items(&mut self, cx: &mut Context<Self>) {
        // A closing panel keeps showing what it had, so an answer that lands as it lifts away
        // does not reshuffle it.
        if !self.open {
            return;
        }
        let search = self.search.read(cx);
        let hits: Vec<Hit> = match search.query().trim().is_empty() {
            true => recent(cx),
            false => search.hits().iter().take(MAX_HITS).cloned().collect(),
        };

        // A result the arrow keys moved to keeps the cursor as a new answer reorders the list,
        // and its place does when that result is gone.
        if let Cursor::On(idx) = self.cursor {
            let picked = self.hits.get(idx).map(Hit::key);
            let found = picked.and_then(|key| hits.iter().position(|hit| hit.key() == key));
            let kept = found.or_else(|| hits.len().checked_sub(1).map(|last| idx.min(last)));
            self.cursor = kept.map_or(Cursor::First, Cursor::On);
            if let Some(idx) = kept {
                self.scroll.scroll_to_item(idx);
            }
        }
        self.hits = hits;
        cx.notify();
    }

    /// The row under the keyboard cursor, if there is one.
    fn selected(&self) -> Option<usize> {
        match self.cursor {
            Cursor::First => (!self.hits.is_empty()).then_some(0),
            Cursor::On(idx) => Some(idx),
            Cursor::Field => None,
        }
    }

    /// Moves the keyboard cursor to the result at `idx` and scrolls it into view. The keyboard
    /// itself stays in the field, so typing goes on refining the query.
    fn choose(&mut self, idx: usize, cx: &mut Context<Self>) {
        self.cursor = Cursor::On(idx);
        self.scroll.scroll_to_item(idx);
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _window: &mut Window, cx: &mut Context<Self>) {
        let total = self.hits.len();
        if total == 0 {
            return;
        }
        let idx = match self.selected() {
            None => 0,
            Some(i) => (i + 1).min(total - 1),
        };
        self.choose(idx, cx);
    }

    fn select_previous(
        &mut self,
        _: &SelectPrevious,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.selected() else {
            return;
        };
        // Up from the first result lets go of the list, the keyboard staying in the field.
        match current.checked_sub(1) {
            Some(idx) => self.choose(idx, cx),
            None => {
                self.cursor = Cursor::Field;
                cx.notify();
            }
        }
    }

    /// Enter: plays the chosen song at once and opens anything else. With no result chosen it
    /// opens the search page for what is typed.
    fn activate(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        match self.target() {
            Some(hit) => enter_hit(&hit, &self.playback, cx),
            None => {
                let query = self.input.read(cx).text().trim().to_owned();
                cx.emit(PowerbarEvent::Search(query));
            }
        }
        self.close(window, cx);
    }

    /// Ctrl+Enter: opens the page of the chosen result, a song's included.
    fn details(&mut self, _: &PowerbarDetails, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(hit) = self.target() {
            hit.remember(cx);
            navigate_hit(&hit, cx);
        }
        self.close(window, cx);
    }

    /// Shift+Enter: queues the chosen song. Other results have nothing to queue.
    fn queue(&mut self, _: &PowerbarQueue, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.target() else {
            return;
        };
        let Hit::Song(track) = &hit else {
            return;
        };
        let track = track.as_ref().clone();
        hit.remember(cx);
        self.playback
            .update(cx, |playback, cx| playback.enqueue(track, cx));
        self.close(window, cx);
    }

    /// Whether the panel lists the search history rather than answers to a query.
    fn recalling(&self, cx: &App) -> bool {
        self.input.read(cx).text().trim().is_empty()
    }

    /// Drops `hit` from the search history and the list, the keyboard cursor staying put.
    fn forget(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        hit.forget(cx);
        self.rebuild_items(cx);
    }

    /// The result the keys act on, the one under the keyboard cursor.
    fn target(&self) -> Option<Hit> {
        self.selected().and_then(|idx| self.hits.get(idx)).cloned()
    }

    /// Whether `hit` is what plays right now, which turns its play button into pause.
    fn playing(&self, hit: &Hit, cx: &App) -> bool {
        match hit {
            Hit::Song(_) | Hit::Station(_) => {
                self.current(hit) && self.playback_status.1 == Some(true)
            }
            _ => origin_of(hit).is_some_and(|origin| self.playback.read(cx).engaged(&origin, cx)),
        }
    }

    /// Whether `hit` is the song or station loaded in the player now, playing or paused.
    fn current(&self, hit: &Hit) -> bool {
        playable(hit).is_some_and(|id| Some(id) == self.playback_status.0)
    }

    /// The card for one result, marked when the keyboard cursor rests on it and tinted when it
    /// is the song or station playing now.
    fn hit_row(
        &self,
        hit: &Hit,
        item_idx: usize,
        total: usize,
        on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        on_play: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Card {
        let chosen = self.selected() == Some(item_idx);
        let current = self.current(hit);

        hit_card(hit, item_idx, true, current, cx)
            .chosen(chosen)
            .aria_position_in_set(item_idx + 1)
            .aria_size_of_set(total)
            .when(chosen, |card| {
                card.aria_selected(true).aria_active_descendant()
            })
            .press(on_open)
            .play(self.playing(hit, cx), on_play)
    }

    /// One row per result in the order the search ranked them, each wrapped in its entrance.
    /// A row of the search history has a button that drops it.
    fn results(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let total = self.hits.len();
        let recalling = self.recalling(cx);
        let muted = cx.theme().muted_foreground;
        self.hits
            .iter()
            .enumerate()
            .map(|(item_idx, hit)| {
                let shown = self.cascade.level(&hit.key(), window, cx);
                let opened = hit.clone();
                let played = hit.clone();
                let entered = self.playback.clone();
                let playback = self.playback.clone();
                let open_entity = cx.entity();
                let play_entity = cx.entity();
                let card = self.hit_row(
                    hit,
                    item_idx,
                    total,
                    move |_, window, cx| {
                        enter_hit(&opened, &entered, cx);
                        open_entity.update(cx, |this, cx| this.close(window, cx));
                    },
                    move |_, window, cx| {
                        toggle_hit(&played, &playback, cx);
                        play_entity.update(cx, |this, cx| this.close(window, cx));
                    },
                    cx,
                );
                let forgotten = hit.clone();
                let forget = cx.entity();
                let card = card.when(recalling, |card| {
                    card.collapsed_action(
                        Button::new(("powerbar-forget", item_idx))
                            .ghost()
                            .small()
                            .mr_1()
                            .icon("icons/x.svg")
                            .tooltip("search-forget")
                            .tint(muted)
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                forget.update(cx, |this, cx| this.forget(&forgotten, cx));
                            }),
                    )
                });
                Cascade::surface(card, shown).into_any_element()
            })
            .collect()
    }

    /// What shows under the field while there is a query and nothing to list for it: a spinner
    /// while the answer is on its way, the reason with a retry when the search failed, and "no
    /// matches" once it came back empty.
    fn quiet(&self, cx: &App) -> Option<AnyElement> {
        let search = self.search.read(cx);
        if search.query().is_empty() || !self.hits.is_empty() {
            return None;
        }
        if search.is_loading() {
            return Some(
                div()
                    .flex()
                    .justify_center()
                    .p(cx.theme().metrics.pad * 2.)
                    .child(Spinner::new("powerbar-loading"))
                    .into_any_element(),
            );
        }
        if let Some(reason) = search.error() {
            let again = self.search.clone();
            let query = search.query().to_owned();
            return Some(
                trouble::lost(
                    "powerbar-lost",
                    t!("trouble-not-loaded"),
                    Some(reason),
                    move |_, _, cx| again.update(cx, |search, cx| search.ask(&query, cx)),
                    cx,
                )
                .into_any_element(),
            );
        }
        Some(spoken_vacant("powerbar-empty", t!("search-no-matches"), cx).into_any_element())
    }

    /// The row of key hints along the foot of the panel.
    /// The Enter hint names what Enter does to the result it would act on, or says it searches
    /// when the cursor is in the field. The other two hints show only for a song, which is what
    /// they queue and open.
    fn hints(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let target = self.target();
        let song = matches!(target, Some(Hit::Song(_)));
        let enter = match target {
            Some(Hit::Song(_) | Hit::Station(_)) => t!("common-play"),
            Some(_) => t!("powerbar-open"),
            None => t!("search-submit"),
        };
        let hint = |id: &'static str, keystroke: &'static str, label: SharedString| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .child(Kbd::new(keystroke).spoken(id))
                .child(label)
        };

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_1()
            .px(theme.metrics.pad * 2.)
            .py(theme.metrics.pad)
            .border_t_1()
            .border_color(theme.border)
            .text_size(theme.text(Text::Small))
            .text_color(theme.muted_foreground)
            .child(hint("powerbar-hint-enter", "enter", enter))
            .when(song, |this| {
                this.child(hint(
                    "powerbar-hint-details",
                    "secondary-enter",
                    t!("powerbar-song"),
                ))
                .child(hint(
                    "powerbar-hint-queue",
                    "shift-enter",
                    t!("powerbar-queue"),
                ))
            })
    }
}

impl Render for Powerbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (target, config) = match self.open {
            true => (1., ARRIVE),
            false => (0., LEAVE),
        };
        let shown = self.shown.follow(target, config, REST, window, cx);
        if !self.open && self.shown.resting() {
            return div().into_any_element();
        }

        let theme = *cx.theme();
        let frosted = blurring(cx) && effects();
        let fade = shown.clamp(0., 1.);
        let gone = 1. - fade;

        let chrome = snapped(theme.metrics.title_bar, window);
        let viewport = window.viewport_size();
        let room = viewport.height - chrome;
        let width = (theme.metrics.cover * WIDTH).min(viewport.width - theme.metrics.inset * 2.);
        let radius = corners(theme.radius);
        let reach = room * REACH;
        let tall = snapped(theme.metrics.list_row, window) * self.hits.len() as f32
            + snapped(theme.metrics.pad, window) * 2.;

        self.cascade
            .show(self.hits.iter().map(|hit| SharedString::from(hit.key())));
        let results = self.results(window, cx);
        let quiet = self.quiet(cx);
        let empty = results.is_empty() && quiet.is_none();

        let body = div()
            .flex()
            .flex_col()
            .w_full()
            .when(self.recalling(cx) && !self.hits.is_empty(), |this| {
                let label = t!("search-recent");
                this.child(
                    eyebrow(label.clone(), cx)
                        .id("powerbar-recent-heading")
                        .role(Role::Heading)
                        .aria_level(2)
                        .aria_label(label)
                        .px(theme.metrics.pad * 2.)
                        .pt(theme.metrics.pad * 1.5),
                )
            })
            .map(|this| match quiet {
                Some(quiet) => this.child(quiet),
                // The results stand as tall as their rows up to the reach, a definite height the
                // scroller can fill, and scroll from there.
                None => this.child(
                    div()
                        .id("powerbar-results")
                        .role(Role::ListBox)
                        .aria_label(match self.recalling(cx) {
                            true => t!("search-recent"),
                            false => t!("search-results"),
                        })
                        .flex()
                        .flex_col()
                        .w_full()
                        .h(tall.min(reach))
                        .child(
                            Scroller::new("powerbar-scroll", &self.scrollbar)
                                .fade_scrolled(FADE)
                                .flex()
                                .flex_col()
                                .p(theme.metrics.pad)
                                .children(results),
                        ),
                ),
            })
            // The key hints only make sense with something to act on, so they arrive with the
            // first results and ride the same growing height.
            .when(!self.hits.is_empty(), |this| this.child(self.hints(cx)));
        let body = self.unfold.wrap(body, empty, window, cx);
        let height = self.unfold.height();

        let panel = div()
            .id("powerbar-panel")
            .role(Role::Dialog)
            .aria_label(t!("powerbar-title"))
            .relative()
            .occlude()
            .w_full()
            .flex()
            .flex_col()
            .rounded(radius)
            .border_1()
            .border_color(theme.border)
            .bg(popover_fill(cx))
            .text_color(theme.popover_foreground)
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .px(theme.metrics.pad)
                    .text_size(theme.text(Text::Large))
                    .child(self.input.clone()),
            )
            .child(body.when(height > Pixels::ZERO, |this| {
                this.border_t_1().border_color(theme.border)
            }))
            // The arrival is a paint filter, so the frost cannot ride it and fades in on its own
            // underneath instead.
            .when(shown != 1., |this| {
                this.opacity(fade)
                    .layer_translate(point(px(0.), -DROP * (1. - shown)))
                    .layer_scale(1. - (1. - ZOOM) * (1. - shown))
                    .layer_scale_origin(point(0.5, 0.))
            })
            .map(|this| match BLUR * gone {
                blur if blur > BLUR_LEAST && effects() => this.blur(blur),
                _ => this,
            });

        let scrim = div()
            .id("powerbar-scrim")
            .absolute()
            .inset_0()
            .bg(theme.background.opacity(SCRIM * fade))
            .when(frosted && SCRIM_BLUR * fade > BLUR_LEAST, |this| {
                this.backdrop_blur(SCRIM_BLUR * fade)
            })
            .when(self.open, |this| {
                this.occlude()
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.close(window, cx);
                        }),
                    )
            });

        let column = div()
            .absolute()
            .top(chrome + room * PERCH)
            .left((viewport.width - width) / 2.)
            .w(width)
            .when(frosted, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .backdrop_blur(FROST)
                        .opacity(fade * fade),
                )
            })
            .child(panel);

        let frame = div()
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .when(self.open, |this| {
                this.key_context(POWERBAR_CONTEXT)
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(Self::select_previous))
                    .on_action(cx.listener(Self::activate))
                    .on_action(cx.listener(Self::queue))
                    .on_action(cx.listener(Self::details))
                    .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }))
            })
            .child(scrim)
            .child(column);

        deferred(
            anchored()
                .position(point(Pixels::ZERO, Pixels::ZERO))
                .child(frame),
        )
        .into_any_element()
    }
}

/// The latest of the search history, as many as the panel lists.
fn recent(cx: &App) -> Vec<Hit> {
    Hit::recent(cx).into_iter().take(MAX_HITS).collect()
}

fn navigate_hit(hit: &Hit, cx: &mut App) {
    match hit {
        Hit::Song(track) => {
            if let Some(id) = &track.id {
                navigate(Destination::Song(SharedString::from(id.to_string())), cx);
            }
        }
        Hit::Artist(artist) => {
            if let Some(id) = &artist.id {
                navigate(Destination::Artist(SharedString::from(id.text())), cx);
            }
        }
        Hit::Album(album) => {
            navigate(Destination::Album(SharedString::from(album.id.text())), cx);
        }
        Hit::Playlist(list) => {
            navigate(
                Destination::Playlist(SharedString::from(list.id.text())),
                cx,
            );
        }
        Hit::Station(_) => navigate(Destination::Radio, cx),
    }
}

/// The id of the track a song or station result plays, which the player reports while it is
/// loaded.
fn playable(hit: &Hit) -> Option<TrackId> {
    match hit {
        Hit::Song(track) => track.id.clone(),
        Hit::Station(station) => station.track().id,
        Hit::Artist(_) | Hit::Album(_) | Hit::Playlist(_) => None,
    }
}

/// The origin that playing `hit` starts, for every kind but a song, which starts a radio, and a
/// station, which tunes in.
fn origin_of(hit: &Hit) -> Option<Origin> {
    match hit {
        Hit::Song(_) | Hit::Station(_) => None,
        Hit::Artist(artist) => Some(Origin::artist(artist.id.clone()?).named(artist.name.clone())),
        Hit::Album(album) => Some(Origin::album(album.id.clone()).named(album.name.clone())),
        Hit::Playlist(list) => Some(Origin::playlist(list.id.clone()).named(list.name.clone())),
    }
}

/// What Enter or a click on a row does: a song starts playing with its radio after it, a station
/// tunes in, and any other result opens its page. Either way the result moves to the top of the
/// search history.
fn enter_hit(hit: &Hit, playback: &Entity<Playback>, cx: &mut App) {
    hit.remember(cx);
    match hit {
        Hit::Song(track) => playback.update(cx, |playback, cx| playback.play_radio(track, cx)),
        Hit::Station(station) => tune_all(&station.track(), cx),
        _ => navigate_hit(hit, cx),
    }
}

/// The play button on a result: pauses or resumes what already plays from it, and starts it
/// otherwise. The result moves to the top of the search history.
fn toggle_hit(hit: &Hit, playback: &Entity<Playback>, cx: &mut App) {
    hit.remember(cx);
    if let Hit::Station(station) = hit {
        let track = station.track();
        match track_status(&track, playback, cx).0 {
            true => playback.update(cx, |playback, cx| playback.toggle_play(cx)),
            false => tune_all(&track, cx),
        }
        return;
    }
    playback.update(cx, |playback, cx| match (hit, origin_of(hit)) {
        (Hit::Song(track), _) => {
            let current = track.id.is_some()
                && playback.track().and_then(|playing| playing.id.as_ref()) == track.id.as_ref();
            match current {
                true => playback.toggle_play(cx),
                false => playback.play_radio(track, cx),
            }
        }
        (_, Some(origin)) => playback.toggle_origin(&origin, cx),
        (_, None) => {}
    });
}
