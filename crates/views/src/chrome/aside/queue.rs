//! The queue tab of the panel: its rows, what dropping onto it does and the pin that keeps the
//! playing song in view.

use std::{collections::HashSet, ops::Range, path::PathBuf, rc::Rc};

use gpui::prelude::*;

use gpui::accesskit::{Role, Toggled};
use gpui::{
    App, Bounds, ClickEvent, Context, Div, DragMoveEvent, Entity, ExternalPaths, FocusHandle,
    Modifiers, MouseButton, MouseDownEvent, Pixels, Point, Render, SharedString,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use i18n::t;
use music::{Contributor, RadioSeed, Shape, Track};
use router::{Destination, LibraryTab, Link as _};
use state::{
    ListenMode, Playback, Queue, QueuePosition, QueueSections as Sections, QueueSlot as Slot,
    QueueView, Shelf, Sonora, Whence,
};
use ui::{
    ActiveTheme as _, Button, Card, ClippedText, Deselect, Dismiss, DraggedPin, Edge, Emphasis,
    Emphasized as _, Glowing as _, Label, PREFETCH_REACH, Perch, Pin, PinKind, Pinnable as _,
    Popup, Scrollbar, Scroller, Spot, Text, drop_gap, drop_marker, picked_gap_sits, prefetch,
    snapped,
};

use crate::chrome::{Chrome, PlayerBar, jam, section_label};
use crate::shared::account::contributor_page;
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::effects;
use crate::shared::menus::ItemMenu;
use crate::shared::pins::Pinned as _;

use super::sheet::FADE;
use super::{PanelFrame, PanelHeader};

const QUEUE: &str = "queue";
/// How many text heights across the picture of whoever queued a song is.
const ADDER_FACE: f32 = 1.4;
const BULLET: SharedString = SharedString::new_static("·");
/// Blank rows after the last queued song, on top of the ones that clear the player bar.
const TAIL_ROWS: usize = 1;

/// What a drop onto the queue carried: drag within the app, or files from another program.
enum Dragged<'a> {
    Pin(&'a DraggedPin),
    Paths(&'a [PathBuf]),
}

/// Where the last pin of the now-playing heading asked the queue to rest, kept until it lands.
#[derive(Clone, Copy)]
struct Pinned {
    goal: Pixels,
    /// How many rows the queue listed when the pin was last applied.
    rows: usize,
    /// The offset gpui settled on after that, or `None` before the list has been laid out again.
    rested: Option<Pixels>,
    /// The scrollbar's nudge count at the pin, which moves once the reader scrolls themselves.
    nudges: u64,
}

#[derive(Clone)]
struct ContextMenuState {
    track: Track,
    revision: u64,
    position: Point<Pixels>,
}

#[derive(Clone, Copy)]
struct RowLook {
    playing: bool,
    drop_line: Option<Edge>,
    /// Whether the row is a song someone queued by hand, which names who did when it is known.
    queued: bool,
    /// Whether the row can be picked, moved and removed.
    editable: bool,
    /// Whether the row is in this app's own queue.
    own: bool,
    /// Whether the provider mixed the song in as a recommendation.
    recommended: bool,
    /// Whether the row is part of the picked selection, which a drag moves together.
    picked: bool,
}

/// The queue rows picked in the panel, by the occurrence identity of each song, so a pick stays
/// with its song while the queue moves under it.
#[derive(Clone, Default)]
struct Picked {
    uids: HashSet<String>,
    /// The row a shift click walks from.
    anchor: Option<String>,
}

impl Picked {
    fn clear(&mut self) {
        self.uids.clear();
        self.anchor = None;
    }

    fn is_empty(&self) -> bool {
        self.uids.is_empty()
    }

    fn holds(&self, uid: &str) -> bool {
        self.uids.contains(uid)
    }

    /// Picks `uid` as a click does: alone, toggled into the set with the secondary modifier, or
    /// as a walk from the anchor to it with shift, over the rows `order` lists. Unpicking the
    /// anchor hands it to the nearest picked row after it, or before it, as the table does.
    fn pick(&mut self, uid: &str, order: &[String], extend: bool, toggle: bool) {
        if toggle {
            if self.uids.insert(uid.to_owned()) {
                self.anchor = Some(uid.to_owned());
            } else {
                self.uids.remove(uid);
                if self.anchor.as_deref() == Some(uid) {
                    self.anchor = self.nearest(uid, order);
                }
            }
            return;
        }
        if extend && let Some(anchor) = self.anchor.as_ref() {
            let from = order.iter().position(|held| held == anchor);
            let to = order.iter().position(|held| held == uid);
            if let (Some(from), Some(to)) = (from, to) {
                let (low, high) = (from.min(to), from.max(to));
                self.uids = order[low..=high].iter().cloned().collect();
                return;
            }
        }
        self.uids.clear();
        self.uids.insert(uid.to_owned());
        self.anchor = Some(uid.to_owned());
    }

    /// The picked row closest to `uid` in `order`, looking after it first.
    fn nearest(&self, uid: &str, order: &[String]) -> Option<String> {
        let at = order.iter().position(|held| held == uid)?;
        let (before, after) = order.split_at(at);
        after
            .iter()
            .chain(before.iter().rev())
            .find(|held| self.holds(held))
            .cloned()
    }

    /// Drops picks `listed` no longer answers for, and the anchor with its row.
    fn retain(&mut self, listed: impl Fn(&str) -> bool) {
        self.uids.retain(|uid| listed(uid));
        if self
            .anchor
            .as_deref()
            .is_some_and(|anchor| !self.uids.contains(anchor))
        {
            self.anchor = None;
        }
    }
}

/// The queue tab of the side panel: what plays before and after the song now playing, which a
/// drop of songs or files adds to and a drag reorders.
pub(crate) struct QueuePanel {
    queue: Entity<Queue>,
    playback: Entity<Playback>,
    context_menu: Option<ContextMenuState>,
    track_menu: ItemMenu,
    drop_gap: Option<usize>,
    /// The queue rows picked in the panel, which a drag moves together.
    picked: Picked,
    /// The history rows picked in the panel, which a drag copies into the queue together. Only
    /// one of the two sections holds picks at a time.
    past_picked: Picked,
    /// Whether the press now bubbling up started on a row, so the panel keeps the picks.
    row_pressed: bool,
    /// Holds the focus once a row is picked, so Escape reaches the panel.
    focus: FocusHandle,
    /// The queue row being dragged, kept so a release outside the panel can remove it.
    dragged_queue: Option<(Spot, DraggedPin)>,
    scroll: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    past_len: usize,
    /// The id of the steered device's track the list was last pinned for, or `None` over this
    /// app's own queue. A change pins the now-playing row again.
    queue_track: Option<music::TrackId>,
    anchor: bool,
    /// The last pin while it has not landed yet, cleared once it does.
    queue_pin: Option<Pinned>,
    pub(super) panel: PanelFrame,
}

impl QueuePanel {
    pub(super) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        panel: PanelFrame,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&queue, |this, _, cx| {
            this.settle_menu(cx);
            this.panel.redraw(cx);
        })
        .detach();
        cx.observe(&playback, |this, _, cx| {
            this.settle_menu(cx);
            this.panel.redraw(cx);
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |this, _, cx| this.panel.redraw(cx))
            .detach();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            if this.context_menu.is_some() {
                this.panel.redraw(cx);
            }
        })
        .detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |this, _, cx| this.panel.redraw(cx))
            .detach();

        let me = cx.entity_id();
        let scroll = UniformListScrollHandle::new();
        let scrollbar =
            cx.new(|_| Scrollbar::new(scroll.0.borrow().base_handle.clone()).watching(me));
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));

        Self {
            queue,
            playback,
            context_menu: None,
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            drop_gap: None,
            picked: Picked::default(),
            past_picked: Picked::default(),
            row_pressed: false,
            focus: cx.focus_handle(),
            dragged_queue: None,
            scroll,
            scrollbar,
            past_len: 0,
            queue_track: None,
            anchor: true,
            queue_pin: None,
            panel,
        }
    }

    /// The queue on show, of this app or of the device that plays.
    fn listing(&self, cx: &App) -> QueueView {
        self.playback.read(cx).shown_queue(cx)
    }

    /// Closes the menu of a row once the order of the queue has changed under it.
    fn settle_menu(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = self.context_menu.as_ref().map(|menu| menu.revision) else {
            return;
        };
        if self.listing(cx).revision(cx) != opened {
            self.track_menu.reset(cx);
            self.context_menu = None;
        }
    }

    /// Pins the now-playing row again on the next draw.
    pub(super) fn anchor(&mut self, cx: &mut Context<Self>) {
        self.anchor = true;
        cx.notify();
    }

    pub(super) fn menu_open(&self) -> bool {
        self.context_menu.is_some()
    }

    pub(super) fn scrollbar_active(&self, cx: &App) -> bool {
        self.scrollbar.read(cx).hovered()
    }

    /// Closes the track menu over the queue.
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    /// The controls that change the queue, at the end of the panel's title row. The queue of another device
    /// has no Reset, and the switch of the similar songs only where that device lets others use it.
    fn controls(&self, listing: &QueueView, cx: &mut Context<Self>) -> Div {
        let theme = *cx.theme();
        let own = listing.is_own();
        let playback = self.playback.read(cx);
        let autoplay = playback.shown_autoplay(cx);
        let runs_out = playback.shown_repeat(cx).runs_out();

        div()
            .flex()
            .items_center()
            .gap_1()
            .when_some(autoplay, |this, autoplay| {
                this.child(
                    Button::new("toggle-radio")
                        .ghost()
                        .small()
                        .icon("icons/radio.svg")
                        .tooltip("queue-radio")
                        .aria_toggled(Toggled::from(autoplay && runs_out))
                        .tint(match autoplay {
                            true => theme.primary,
                            false => theme.muted_foreground,
                        })
                        .disabled(!runs_out)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.playback
                                .update(cx, |playback, cx| playback.toggle_autoplay(cx));
                        })),
                )
            })
            .when(own, |this| {
                this.child(
                    Button::new("reset-queue")
                        .ghost()
                        .small()
                        .label(t!("queue-reset"))
                        .tint(theme.muted_foreground)
                        .disabled(!self.queue.read(cx).reordered())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.queue.update(cx, |queue, cx| queue.reset(cx));
                        })),
                )
            })
            .child(
                Button::new("clear-queue")
                    .ghost()
                    .small()
                    .label(t!("queue-clear"))
                    .tint(theme.muted_foreground)
                    .disabled(!listing.can_clear(cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.playback
                            .update(cx, |playback, cx| playback.clear_queued(cx));
                    })),
            )
    }

    /// The picked rows as upcoming indices, in play order. An occurrence can sit in the history
    /// and in the queue at once (a replay), so the queue's own order answers which upcoming row
    /// a picked song is, never the first place the whole queue holds it. The queue is walked
    /// once, so a wide selection costs no more than the queue is long.
    fn picked_rows(&self, cx: &App) -> Vec<usize> {
        self.listing(cx)
            .upcoming_uids(cx)
            .iter()
            .enumerate()
            .filter(|(_, uid)| self.picked.holds(uid))
            .map(|(index, _)| index)
            .collect()
    }

    /// The pins of the picked songs in queue order, which a drag of the selection carries out of
    /// the queue. Stations and songs without an id stay behind, though a move within the queue
    /// takes every picked row.
    fn picked_pins(&self, listing: &QueueView, cx: &App) -> Rc<[Pin]> {
        let uids = || listing.upcoming_uids(cx);
        song_pins(&self.picked, uids, |at| {
            listing.track(QueuePosition::Upcoming(at), cx)
        })
    }

    /// The pins of the picked history songs in play order, which a drag copies into the queue.
    fn past_picked_pins(&self, listing: &QueueView, cx: &App) -> Rc<[Pin]> {
        let uids = || listing.past_uids(cx);
        song_pins(&self.past_picked, uids, |at| {
            listing.track(QueuePosition::Past(at), cx)
        })
    }

    /// The picked rows a drag pressed on upcoming row `held` moves together, when that row is
    /// one of several picked. A drag from a row outside the selection moves that row alone.
    fn picked_move(&self, held: Spot, cx: &App) -> Option<Vec<usize>> {
        let rows = self.picked_rows(cx);
        (rows.len() > 1 && rows.contains(&held.index)).then_some(rows)
    }

    /// Picks the queue row `uid` as a click with `modifiers` does, over the rows the queue lists.
    fn pick(&mut self, uid: &str, extend: bool, toggle: bool, cx: &mut Context<Self>) {
        let order = self.listing(cx).upcoming_uids(cx);
        self.past_picked.clear();
        self.picked.pick(uid, &order, extend, toggle);
        cx.notify();
    }

    /// Picks the history row `uid` as a click does, over the rows the history lists.
    fn pick_past(&mut self, uid: &str, extend: bool, toggle: bool, cx: &mut Context<Self>) {
        let order = self.listing(cx).past_uids(cx);
        self.picked.clear();
        self.past_picked.pick(uid, &order, extend, toggle);
        cx.notify();
    }

    fn has_picks(&self) -> bool {
        !self.picked.is_empty() || !self.past_picked.is_empty()
    }

    fn clear_picks(&mut self) {
        self.picked.clear();
        self.past_picked.clear();
    }

    /// Drops picks for songs the queue no longer lists, or every pick over a queue that cannot be edited. A song that plays again can sit in the history and
    /// the queue at once, so only the upcoming entries keep a pick, and the upcoming ids are
    /// gathered once rather than searched for each pick.
    fn settle_picked(&mut self, listing: &QueueView, cx: &App) {
        if !listing.editable() {
            self.clear_picks();
        }
        if !self.picked.is_empty() {
            let listed: HashSet<String> = listing.upcoming_uids(cx).into_iter().collect();
            self.picked.retain(|uid| listed.contains(uid));
        }
        if !self.past_picked.is_empty() {
            let played: HashSet<String> = listing.past_uids(cx).into_iter().collect();
            self.past_picked.retain(|uid| played.contains(uid));
        }
    }

    /// Clears every pick on Escape, which the workspace sends as `Deselect` or `Dismiss`, or lets
    /// the key go on when nothing is picked. While a drag of the picks runs, the key does nothing.
    fn deselect(&mut self, cx: &mut Context<Self>) {
        if !self.has_picks() {
            cx.propagate();
            return;
        }
        // A drag carries the picks it started with, so they stay until it ends.
        if cx.has_active_drag() {
            return;
        }
        self.clear_picks();
        cx.notify();
    }

    /// Clears every pick after a press that landed on no row.
    fn drop_picks(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.row_pressed) || !self.has_picks() {
            return;
        }
        self.clear_picks();
        cx.notify();
    }

    fn set_gap(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        row: usize,
        dragged: Option<&DraggedPin>,
        cx: &mut Context<Self>,
    ) {
        let Some(gap) = drop_gap(bounds, position, row) else {
            return;
        };
        let gap = match dragged.and_then(|dragged| dragged.spot(QUEUE)) {
            Some(held) => {
                // The gaps a drag's rows already sit in are where the drop would change
                // nothing, so they are not offered.
                let sits = match self.picked_move(held, cx) {
                    Some(rows) => picked_gap_sits(&rows, gap),
                    None => gap == held.index || gap == held.index + 1,
                };
                (!sits).then_some(gap)
            }
            None => Some(gap),
        };
        if self.drop_gap != gap {
            self.drop_gap = gap;
            cx.notify();
        }
    }

    /// Applies a drop anywhere on the queue at the gap the marker shows, since the marker reaches
    /// past a row into the header and spacing around it. A track moved within the queue stays put
    /// when no gap is marked, and a track dragged in from elsewhere then goes to the end. Files
    /// from another program go in at the marked gap, or at the end when none is marked.
    fn land(&mut self, dropped: Dragged<'_>, cx: &mut Context<Self>) {
        let gap = self.drop_gap.take();
        match dropped {
            Dragged::Pin(dragged) => match (dragged.spot(QUEUE), gap) {
                (Some(held), Some(gap)) => {
                    let rows = self.picked_move(held, cx);
                    let rows = rows.unwrap_or_else(|| vec![held.index]);
                    if self.listing(cx).revision(cx) == held.revision {
                        self.playback
                            .update(cx, |playback, cx| playback.move_upcoming(&rows, gap, cx));
                    }
                }
                (Some(_), None) => {}
                (None, gap) => self.playback.update(cx, |playback, cx| {
                    playback.enqueue_pins(&dragged.pins(), gap, cx)
                }),
            },
            Dragged::Paths(paths) => self.playback.update(cx, |playback, cx| {
                playback.enqueue_paths(paths.to_vec(), gap, cx)
            }),
        }
        cx.notify();
    }

    /// Removes the dragged row only if it was released past the panel, away from any place that
    /// takes it, and still names the same occurrence in the queue.
    fn remove_dragged(&mut self, cx: &mut Context<Self>) {
        let Some((spot, dragged)) = self.dragged_queue.take() else {
            return;
        };
        if !cx.has_active_drag() || !dragged.discards() {
            return;
        }
        let listing = self.listing(cx);
        if listing.revision(cx) != spot.revision {
            return;
        }
        let Some(uid) = listing.uid(QueuePosition::Upcoming(spot.index), cx) else {
            return;
        };
        self.playback
            .update(cx, |playback, cx| playback.remove_queued(&uid, cx));
    }

    fn row(
        track: Track,
        index: usize,
        position: QueuePosition,
        queue_revision: u64,
        (look, listing, group): (RowLook, &state::QueueView, &Rc<[Pin]>),
        (place, total): (usize, usize),
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let RowLook { editable, own, .. } = look;
        let theme = *cx.theme();
        let queue_index = position.upcoming().filter(|_| editable);
        let uid = listing.uid(position, cx);
        let remote_pick = listing.remote_pick(position, cx);
        let play_uid = uid.clone();
        let press_pick = remote_pick.clone();
        let press_uid = uid.clone();
        let current = position == QueuePosition::Current;
        // what another device has played stays in its history
        let removable = !current && (own || queue_index.is_some());
        let title = match position {
            QueuePosition::Past(_) => theme.muted_foreground,
            QueuePosition::Current => theme.primary,
            QueuePosition::Upcoming(_) => theme.foreground,
        };
        let station = ListenMode::of(Some(&track)).live();
        let pin = track.pin();
        let menu_track = track.clone();
        // A queue entry keeps its uid while it moves, so its nodes stay put for screen readers.
        let key = match (uid.as_deref(), position) {
            (Some(uid), QueuePosition::Past(_)) => format!("past-{uid}"),
            (Some(uid), QueuePosition::Current) => format!("now-{uid}"),
            (Some(uid), QueuePosition::Upcoming(_)) => format!("next-{uid}"),
            (None, _) => index.to_string(),
        };
        let added = track
            .meta
            .added_by
            .as_deref()
            .filter(|added| look.queued && !added.name.is_empty() && added.name != added.id);
        let mut about = match added {
            Some(added) => format!(
                "{}, {}",
                track.artists,
                t!("queue-added-by", name = added.name.as_str())
            ),
            None => track.artists.to_string(),
        };
        if look.recommended {
            about = format!("{about}, {}", t!("queue-recommended"));
        }
        let about = SharedString::from(about);

        let card = Card::new(
            SharedString::from(format!("queue-track-{key}")),
            SharedString::from(track.name.clone()),
        )
        .aria_description(about)
        .cover(track.cover.as_deref().map(str::to_owned))
        // A row with nothing under its title, as a radio station's is, keeps it centred
        .when(!track.artists.is_empty() || added.is_some(), |card| {
            card.bare_meta(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(
                        ui::InlineLinks::artists(
                            SharedString::from(format!("queue-track-artist-{key}")),
                            &track.artist_refs,
                            track.artists.clone(),
                            theme.muted_foreground,
                        )
                        .without_pin()
                        .text_size(theme.text(Text::Small))
                        .map(|links| match current {
                            true => links.marquee(),
                            false => links.truncate(),
                        }),
                    )
                    .when_some(added, |this, added| {
                        this.child(adder(&key, added, &theme, cx))
                    }),
            )
        })
        .tint(title)
        .when(current, Card::marquee)
        .chosen(look.picked)
        .when(track.explicit, Card::explicit)
        .when(look.recommended, Card::recommended)
        .when(station, |card| card.fallback("icons/radio.svg").stops())
        .when(own || current || remote_pick.is_some(), |card| {
            card.play(
                look.playing,
                cx.listener(move |this, _, _, cx| {
                    this.playback
                        .update(cx, |playback, cx| match (&remote_pick, &play_uid) {
                            _ if current => playback.toggle_play(cx),
                            (Some(pick), _) => playback.jump_remote_queue(pick, cx),
                            (None, Some(uid)) => playback.play_queue(uid, cx),
                            (None, None) => {}
                        });
                }),
            )
        })
        .menu(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            this.track_menu.reset(cx);
            this.context_menu = Some(ContextMenuState {
                track: menu_track.clone(),
                revision: queue_revision,
                position: event.position,
            });
            cx.notify();
        }))
        .when(!current && (own || press_pick.is_some()), |card| {
            card.press(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let (modifiers, clicks) = match event {
                    ClickEvent::Mouse(click) => (click.down.modifiers, click.down.click_count),
                    // A keyboard or screen reader activation plays at once, as a double
                    // click would.
                    _ => (Modifiers::default(), 2),
                };
                // One click on a row of a queue that can be edited picks it, and only a second click,
                // or the play button, plays it. A click with Shift or Ctrl always picks, so fast
                // toggling never plays the row.
                let picking = clicks < 2 || modifiers.shift || modifiers.secondary(cx);
                if editable
                    && picking
                    && let Some(uid) = press_uid.as_deref()
                {
                    window.focus(&this.focus, cx);
                    let (extend, toggle) =
                        (modifiers.shift, modifiers.secondary(cx) && !modifiers.shift);
                    match queue_index {
                        Some(_) => this.pick(uid, extend, toggle, cx),
                        None => this.pick_past(uid, extend, toggle, cx),
                    }
                    return;
                }
                if let Some(pick) = &press_pick {
                    this.playback
                        .update(cx, |playback, cx| playback.jump_remote_queue(pick, cx));
                } else if let Some(uid) = press_uid.as_deref() {
                    this.playback
                        .update(cx, |playback, cx| playback.play_queue(uid, cx));
                }
            }))
        })
        .when(removable, |card| {
            card.collapsed_action(
                Button::new(SharedString::from(format!("remove-queued-track-{key}")))
                    .ghost()
                    .small()
                    .mr_1()
                    .icon("icons/x.svg")
                    .tooltip("menu-remove-from-queue")
                    .tint(theme.muted_foreground)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let Some(uid) = uid.as_deref() else { return };
                        if !own {
                            this.playback
                                .update(cx, |playback, cx| playback.remove_queued(uid, cx));
                            return;
                        }
                        this.queue.update(cx, |queue, cx| {
                            if let Some(position) = queue.position(uid) {
                                queue.remove(position, cx);
                            }
                        });
                    })),
            )
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.row_pressed = true),
        )
        .when_some(queue_index, |this, target| {
            this.on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    let dragged = event.drag(cx).clone();
                    this.set_gap(
                        event.bounds,
                        event.event.position,
                        target,
                        Some(&dragged),
                        cx,
                    );
                }),
            )
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    this.set_gap(event.bounds, event.event.position, target, None, cx);
                },
            ))
        })
        .when_some(pin, |this, pin| match queue_index {
            Some(index) => {
                let group = match look.picked {
                    true => group.clone(),
                    false => Rc::from([]),
                };
                this.pin_from_selection(
                    pin,
                    Spot::new(QUEUE, index).revision(queue_revision),
                    group,
                )
            }
            None if look.picked => this.pin_selection(pin, group.clone()),
            None => this.pin(pin),
        });

        div()
            .id(SharedString::from(format!("queue-track-container-{key}")))
            .role(Role::ListItem)
            .aria_position_in_set(place)
            .aria_size_of_set(total)
            .relative()
            .min_w_0()
            .child(card)
            .when_some(look.drop_line, |this, edge| {
                this.child(drop_marker(edge, cx))
            })
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let ContextMenuState {
            track, position, ..
        } = self.context_menu.clone()?;

        Some(
            Popup::new(position, self.track_menu.for_track(&track, cx))
                .on_close(cx.listener(|this, _, _, cx| this.dismiss(cx))),
        )
    }

    /// The trip back to the now-playing row, or to the top while nothing is playing, once the
    /// queue has drifted far enough from it to want one.
    pub(super) fn recall(&self, window: &Window, cx: &App) -> Option<Div> {
        let sections = self.playback.read(cx).shown_queue(cx).sections;
        let goal = self.resting_offset(&sections, window, cx)?;
        let tooltip = match sections.current {
            true => "queue-return-playing",
            false => "nav-return-top",
        };
        let perch = ui::return_to("queue-return-top", &self.scrollbar, goal, tooltip, cx)?;

        Some(self.panel.raise_perch(perch, cx))
    }

    fn pin(&mut self, sections: &Sections, window: &Window, cx: &Context<Self>) {
        let Some(index) = sections.current_index() else {
            self.anchor = false;
            return;
        };

        let handle = self.scroll.0.borrow().base_handle.clone();
        if handle.bounds().size.height <= px(0.) {
            self.panel.remeasure.wanted.set(true);
            return;
        }

        let goal = Self::pinned_offset(index, window, cx);
        handle.set_offset(gpui::point(handle.offset().x, -goal));
        self.queue_pin = Some(Pinned {
            goal,
            rows: sections.len(),
            rested: None,
            nudges: self.scrollbar.read(cx).nudges(),
        });
        self.anchor = false;
    }

    /// Applies the last pin again when rows arrive under it, as when the upcoming songs load
    /// after the restored one and gpui clamped the pin short. It lets go once the pin lands or
    /// the queue is scrolled away from where it rested.
    fn settle_pin(&mut self, sections: &Sections, cx: &App) {
        let Some(pinned) = self.queue_pin else {
            return;
        };
        let handle = self.scroll.0.borrow().base_handle.clone();
        let at = -handle.offset().y;
        let moved = self.scrollbar.read(cx).nudges() != pinned.nudges
            || pinned
                .rested
                .is_some_and(|rested| (at - rested).abs() > px(0.5));
        if at >= pinned.goal - px(0.5) || moved {
            self.queue_pin = None;
            return;
        }
        self.queue_pin = Some(match sections.len() == pinned.rows {
            true => Pinned {
                rested: Some(at),
                ..pinned
            },
            false => {
                handle.set_offset(gpui::point(handle.offset().x, -pinned.goal));
                Pinned {
                    rows: sections.len(),
                    rested: None,
                    ..pinned
                }
            }
        });
    }

    /// How far `pin` scrolls the queue so the previous song is the only history row left above
    /// the now-playing heading. A queue without history stays at the top. gpui clamps the
    /// offset when it lays the list out, so a queue too short to scroll stays where it fits.
    fn pinned_offset(index: usize, window: &Window, cx: &App) -> Pixels {
        let row = snapped(cx.theme().metrics.list_row, window);
        row * index.saturating_sub(2) as f32
    }

    /// Where the queue rests once `pin` has placed the now-playing row, in scrolled pixels,
    /// clamped the way gpui clamps the list. Zero while nothing is playing, so a recall falls
    /// back to the top, and None before the list has been laid out.
    fn resting_offset(&self, sections: &Sections, window: &Window, cx: &App) -> Option<Pixels> {
        let handle = self.scroll.0.borrow().base_handle.clone();
        if handle.bounds().size.height <= px(0.) {
            return None;
        }
        let Some(index) = sections.current_index() else {
            return Some(Pixels::ZERO);
        };
        let goal = Self::pinned_offset(index, window, cx);
        Some(goal.clamp(Pixels::ZERO, handle.max_offset().y))
    }

    /// The name and page of the collection the current track was queued from. `None` for a track
    /// added on its own or an origin without a name, so the header shows no source.
    fn playing_from(
        origin: &state::Origin,
        shape: impl FnOnce() -> Shape,
    ) -> Option<(SharedString, Destination)> {
        if origin.whence == Whence::Saved && origin.id.as_str() == Pin::LIKED_ID {
            return Some((
                t!("library-liked-songs"),
                Destination::Library(LibraryTab::LikedSongs),
            ));
        }
        let id = SharedString::from(origin.id.text());
        let place = match origin.whence {
            Whence::Album => Destination::Album(id),
            Whence::Playlist => Destination::Playlist(id),
            Whence::Artist => Destination::Artist(id),
            Whence::Radio => Destination::Song(id),
            Whence::CollectionRadio(RadioSeed::Album) => Destination::Album(id),
            Whence::CollectionRadio(RadioSeed::Playlist) => Destination::Playlist(id),
            Whence::CollectionRadio(RadioSeed::Artist) => Destination::Artist(id),
            Whence::Saved | Whence::Local => Destination::Library(LibraryTab::Songs),
            // A station has no page, and Home is where its stations are listed.
            Whence::Station => Destination::Home,
        };
        let name = match origin.whence {
            Whence::Saved => match shape() {
                Shape::Saved => t!("library-liked-songs"),
                Shape::Catalog(_) => t!("nav-songs"),
            },
            Whence::Local => t!("nav-local"),
            Whence::Radio | Whence::CollectionRadio(_) => {
                t!("queue-from-radio", name = origin.name.as_deref()?)
            }
            Whence::Album | Whence::Playlist | Whence::Artist | Whence::Station => {
                origin.name.clone()?.into()
            }
        };

        Some((name, place))
    }

    fn rows(
        &self,
        listing: QueueView,
        sections: Sections,
        cx: &mut Context<Self>,
    ) -> gpui::UniformList {
        let (editable, own) = (listing.editable(), listing.is_own());
        let from = listing.origin(cx).and_then(|origin| {
            Self::playing_from(&origin, || {
                Sonora::global(cx).library.read(cx).shape(Shelf::Streaming)
            })
        });
        let drop_gap = self.drop_gap;
        let upcoming = sections.upcoming;
        let audible = listing.playing;
        // The picked rows the rows draw as picked, and the pins a drag of them carries.
        let selection = self.picked.clone();
        let past_selection = self.past_picked.clone();
        let group = self.picked_pins(&listing, cx);
        let past_group = self.past_picked_pins(&listing, cx);
        // A uniform list only draws rows inside its padding, so the space under a see-through
        // player bar is made of blank rows, which keeps the songs scrolling under it drawn.
        let under = (self.panel.bottom(cx) / cx.theme().metrics.list_row).ceil() as usize;

        uniform_list(
            "queue-rows",
            sections.len() + under + TAIL_ROWS,
            cx.processor(move |_, range: Range<usize>, window, cx| {
                let reach = (range.len() as f32 * PREFETCH_REACH).ceil() as usize;
                let near = (range.start.saturating_sub(reach)..range.start)
                    .chain(range.end..(range.end + reach).min(sections.len()));
                let revision = listing.revision(cx);
                let row = |index, cx: &mut Context<Self>| match sections.slot(index) {
                    None => div().into_any_element(),
                    Some(Slot::Header(key)) => {
                        let label = section_label(key, cx);
                        match (key, from.clone()) {
                            ("queue-now-playing", Some((name, place))) => label
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(cx.theme().text(Text::Small))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(BULLET),
                                )
                                .child(Label::new(t!("queue-from")).eyebrow().spoken("queue-from"))
                                .child(source_link(name, place, cx))
                                .into_any_element(),
                            _ => label.into_any_element(),
                        }
                    }
                    Some(Slot::Track(position)) => {
                        let Some(track) = listing.track(position, cx) else {
                            return div().into_any_element();
                        };
                        let drop_line = match (position.upcoming(), drop_gap) {
                            (Some(queued), Some(gap)) if gap == queued => Some(Edge::Above),
                            (Some(queued), Some(gap))
                                if gap == upcoming && queued + 1 == upcoming =>
                            {
                                Some(Edge::Below)
                            }
                            _ => None,
                        };
                        let look = RowLook {
                            playing: audible && position == QueuePosition::Current,
                            drop_line,
                            queued: sections.kind(position) == Some(state::QueueKind::Queued),
                            editable,
                            own,
                            recommended: listing.recommended(position, cx),
                            picked: listing.uid(position, cx).is_some_and(|uid| match position {
                                QueuePosition::Upcoming(_) => selection.holds(&uid),
                                QueuePosition::Past(_) => past_selection.holds(&uid),
                                QueuePosition::Current => false,
                            }),
                        };
                        let place = track_place(&sections, position);
                        Self::row(
                            track,
                            index,
                            position,
                            revision,
                            (
                                look,
                                &listing,
                                match position {
                                    QueuePosition::Past(_) => &past_group,
                                    _ => &group,
                                },
                            ),
                            place,
                            cx,
                        )
                        .into_any_element()
                    }
                };
                let rows = range.map(|index| row(index, cx)).collect();
                for index in near {
                    prefetch(row(index, cx), window, cx);
                }
                rows
            }),
        )
    }
}

impl Render for QueuePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.panel.remeasure.wanted.set(false);
        self.scrollbar.read(cx).sync();
        let listing = self.playback.read(cx).shown_queue(cx);
        let sections = listing.sections.clone();
        let editable = listing.editable();
        let empty = sections.is_empty();
        self.settle_picked(&listing, cx);
        if !cx.has_active_drag() {
            self.drop_gap = None;
            self.dragged_queue = None;
        }

        // another device tells its history anew with each start, which can leave fewer rows above the song
        let shrunk = !listing.is_own() && sections.past < self.past_len;
        if sections.past > self.past_len || shrunk {
            self.anchor = true;
        }
        self.past_len = sections.past;
        let queue_track = listing
            .track(QueuePosition::Current, cx)
            .and_then(|track| track.id);
        if self.queue_track != queue_track {
            self.queue_track = queue_track;
            self.anchor = true;
        }
        self.settle_pin(&sections, cx);
        if self.anchor {
            self.pin(&sections, window, cx);
        }

        let controls = editable.then(|| self.controls(&listing, cx));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Deselect, _, cx| this.deselect(cx)))
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.deselect(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.drop_picks(cx)),
            )
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left && this.context_menu.is_none() {
                    this.drop_picks(cx);
                }
            }))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    if this.drop_gap.take().is_some() {
                        cx.notify();
                    }
                    let dragged = event.drag(cx);
                    let inside = event.bounds.contains(&event.event.position);
                    let held = dragged
                        .spot(QUEUE)
                        .filter(|spot| editable && this.listing(cx).revision(cx) == spot.revision);
                    // A selection moves within the queue but never leaves it on a drop outside.
                    let group = held.is_some_and(|held| this.picked_move(held, cx).is_some());
                    let spot = held.filter(|_| !group);
                    this.dragged_queue = spot.map(|spot| (spot, dragged.clone()));
                    dragged.mark_discard(spot.is_some() && !inside);
                    if dragged.spot(QUEUE).is_some() {
                        dragged.mark_moving(group && inside);
                    }
                }),
            )
            .when(editable, |this| {
                this.on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.remove_dragged(cx)),
                )
            })
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if this.drop_gap.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                PanelHeader::new("queue-title")
                    .titled(self.panel.titled)
                    .corner(self.panel.corner)
                    .when_some(controls, PanelHeader::controls),
            )
            .child(
                div()
                    .id("queue-drop")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(editable, |this| {
                        this.on_drop(cx.listener(|this, dragged: &DraggedPin, _, cx| {
                            this.land(Dragged::Pin(dragged), cx)
                        }))
                        .on_drop(cx.listener(
                            |this, dragged: &ExternalPaths, _, cx| {
                                this.land(Dragged::Paths(dragged.paths()), cx)
                            },
                        ))
                    })
                    .when(empty, |this| {
                        this.child(
                            Label::new(t!("queue-empty"))
                                .vacant()
                                .spoken("queue-empty")
                                .flex_1(),
                        )
                    })
                    .when(!empty, |this| {
                        this.child(
                            div().flex_1().min_h_0().child(
                                Scroller::listing("queue-rows", &self.scrollbar)
                                    .bottom_inset(self.panel.bottom(cx))
                                    .bar_bottom(self.panel.bar_clearance)
                                    .when(effects(), |this| {
                                        // Beside a floating island the rows fade out at the foot
                                        // as the page does. The fullscreen queue keeps its own.
                                        let under = match self.panel.titled {
                                            true if PlayerBar::floating(window, cx) => {
                                                cx.theme().metrics.inset
                                            }
                                            true => Pixels::ZERO,
                                            false => px(FADE * 0.5),
                                        };
                                        let scrolled =
                                            -self.scroll.0.borrow().base_handle.offset().y
                                                > px(0.5);
                                        let over = match scrolled {
                                            true => cx.theme().metrics.pad * 2.,
                                            false => Pixels::ZERO,
                                        };
                                        this.fade_edges(over, under)
                                    })
                                    .child(
                                        self.rows(listing, sections.clone(), cx)
                                            .px_2()
                                            .pt(cx.theme().metrics.pad)
                                            .track_scroll(&self.scroll)
                                            .size_full(),
                                    ),
                            ),
                        )
                    })
                    .when(self.panel.titled, |this| {
                        this.children(self.recall(window, cx))
                    }),
            )
            .children(self.menu(cx))
            .child(self.panel.remeasure.finish())
    }
}

/// The part of the queue row `key` that names who queued the song: a bullet, their round
/// picture, and "Added by NAME", which opens their page where they have one.
fn adder(key: &str, added: &Contributor, theme: &ui::Theme, cx: &App) -> Div {
    let face = theme.text(Text::Small) * ADDER_FACE;
    let label = t!("queue-added-by", name = added.name.as_str());
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(BULLET)
        .child(jam::adder_face(added, face))
        .child(
            div()
                .id(SharedString::from(format!("queue-adder-{key}")))
                .when_some(contributor_page(added, cx), |this, page| {
                    this.aria_label(label.clone())
                        .hover(|style| style.underline())
                        .link(page)
                })
                .child(label),
        )
}

/// Where the song at `position` stands among every song the queue lists, counted from one and
/// leaving out the section headings, and how many songs that is.
fn track_place(sections: &Sections, position: QueuePosition) -> (usize, usize) {
    let current = usize::from(sections.current);
    let before = match position {
        QueuePosition::Past(at) => at,
        QueuePosition::Current => sections.past,
        QueuePosition::Upcoming(at) => sections.past + current + at,
    };
    (before + 1, sections.past + current + sections.upcoming)
}

/// The song pins of the rows that `picked` holds, in their order. `uids` lists the occurrence ids of all rows
/// and `track` gives the song of one. Fewer than two picks carry nothing, since a single row drags its own pin.
fn song_pins(
    picked: &Picked,
    uids: impl FnOnce() -> Vec<String>,
    track: impl Fn(usize) -> Option<Track>,
) -> Rc<[Pin]> {
    if picked.uids.len() < 2 {
        return Rc::from([]);
    }
    let uids = uids();
    let held = uids.iter().enumerate().filter(|(_, uid)| picked.holds(uid));
    held.filter_map(|(at, _)| track(at)?.pin())
        .filter(|pin| pin.kind == PinKind::Song)
        .collect()
}

fn source_link(name: SharedString, to: Destination, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .id("queue-source")
        .role(Role::Link)
        .aria_label(name.clone())
        .min_w_0()
        .flex_shrink(1.)
        .text_size(theme.text(Text::Small))
        .text_color(theme.muted_foreground)
        .emphasis(Emphasis::Title)
        .cursor_pointer()
        .hover(|style| style.underline())
        .link(to)
        .child(ClippedText::new("name", name).perch(Perch::Above))
        .glowed_text(theme.muted_foreground, theme.foreground)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_favorites_link_back_to_the_pin_while_songs_keep_their_source() {
        let shape = Shape::Catalog(music::Catalog::Fixed);
        assert_eq!(
            QueuePanel::playing_from(&state::liked_origin(), || shape).unwrap(),
            (t!("library-liked-songs"), Destination::from(&Pin::liked()))
        );
        assert_eq!(
            QueuePanel::playing_from(&state::Origin::saved(), || shape).unwrap(),
            (t!("nav-songs"), Destination::Library(LibraryTab::Songs))
        );
    }

    fn listing(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn marks<'a>(picked: &Picked, order: &'a [String]) -> Vec<&'a str> {
        order
            .iter()
            .map(String::as_str)
            .filter(|uid| picked.holds(uid))
            .collect()
    }

    #[test]
    fn a_shift_click_walks_from_the_anchor_both_ways() {
        let order = listing(&["a", "b", "c", "d"]);
        let mut picked = Picked::default();

        picked.pick("b", &order, false, false);
        picked.pick("d", &order, true, false);
        assert_eq!(marks(&picked, &order), ["b", "c", "d"]);

        picked.pick("a", &order, true, false);
        assert_eq!(marks(&picked, &order), ["a", "b"]);
    }

    #[test]
    fn a_secondary_click_toggles_one_row() {
        let order = listing(&["a", "b", "c"]);
        let mut picked = Picked::default();

        picked.pick("a", &order, false, false);
        picked.pick("c", &order, false, true);
        assert_eq!(marks(&picked, &order), ["a", "c"]);

        picked.pick("a", &order, false, true);
        assert_eq!(marks(&picked, &order), ["c"]);
    }

    #[test]
    fn unpicking_the_anchor_hands_it_to_a_picked_row() {
        let order = listing(&["a", "b", "c", "d", "e"]);
        let mut picked = Picked::default();

        picked.pick("a", &order, false, false);
        picked.pick("c", &order, false, true);
        picked.pick("c", &order, false, true);
        picked.retain(|uid| order.iter().any(|held| held == uid));
        picked.pick("e", &order, true, false);
        assert_eq!(marks(&picked, &order), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn a_plain_click_narrows_to_its_row() {
        let order = listing(&["a", "b", "c"]);
        let mut picked = Picked::default();

        picked.pick("a", &order, false, false);
        picked.pick("c", &order, false, true);
        picked.pick("b", &order, false, false);
        assert_eq!(marks(&picked, &order), ["b"]);
    }

    #[test]
    fn pruning_drops_what_the_queue_no_longer_lists() {
        let order = listing(&["a", "b", "c"]);
        let mut picked = Picked::default();
        picked.pick("b", &order, false, false);
        picked.pick("c", &order, false, true);

        picked.retain(|uid| ["a", "b"].contains(&uid));
        assert_eq!(marks(&picked, &order), ["b"]);

        // the anchor goes too, so a shift click after it starts a new walk
        picked.retain(|uid| uid == "a");
        assert!(!picked.holds("b"));
        assert!(picked.anchor.is_none());
    }
}
