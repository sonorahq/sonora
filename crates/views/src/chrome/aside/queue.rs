//! The queue tab of the panel: its rows, what dropping onto it does and the pin that keeps the
//! playing song in view.

use std::rc::Rc;
use std::{ops::Range, path::PathBuf};

use gpui::prelude::*;

use gpui::accesskit::{Role, Toggled};
use gpui::{
    App, Bounds, Context, Div, DragMoveEvent, Entity, ExternalPaths, FontWeight, MouseDownEvent,
    Pixels, Point, Render, SharedString, UniformListScrollHandle, Window, div, px, uniform_list,
};
use i18n::t;
use music::features::Radio;
use music::{Contributor, RadioSeed, Shape, Track};
use router::{Destination, LibraryTab, Link as _};
use state::{
    ListenMode, Playback, Queue, QueuePosition, QueueSections as Sections, QueueSlot as Slot,
    QueueView, Shelf, Sonora, Whence,
};
use ui::{
    ActiveTheme as _, Avatar, Button, Card, ClippedText, DraggedPin, Edge, Faint as _,
    Glowing as _, Initials, Label, PREFETCH_REACH, Perch, Pin, Pinnable as _, Popup, Scrollbar,
    Scroller, Spot, Tails as _, Text, drop_gap, drop_marker, prefetch, snapped,
};

use crate::chrome::{Chrome, PlayerBar, section_label};
use crate::shared::artist_links::ArtistLinks as _;
use crate::shared::effects;
use crate::shared::menus::ItemMenu;
use crate::shared::pins::Pinned as _;

use super::sheet::{FADE, RowLook};
use super::{PanelHeader, Remeasure, bottom, raise_perch};

pub(super) const QUEUE: &str = "queue";
/// How many text heights across the picture of whoever queued a song is.
pub(super) const ADDER_FACE: f32 = 1.4;
pub(super) const BULLET: SharedString = SharedString::new_static("·");
/// Blank rows after the last queued song, on top of the ones that clear the player bar.
pub(super) const TAIL_ROWS: usize = 1;

/// What a drop onto the queue carried: drag within the app, or files from another program.
pub(super) enum Dragged<'a> {
    Pin(&'a DraggedPin),
    Paths(&'a [PathBuf]),
}

/// Where the last pin of the now-playing heading asked the queue to rest, kept until it lands.
#[derive(Clone, Copy)]
pub(super) struct Pinned {
    pub(super) goal: Pixels,
    /// How many rows the queue listed when the pin was last applied.
    pub(super) rows: usize,
    /// The offset gpui settled on after that, or `None` before the list has been laid out again.
    pub(super) rested: Option<Pixels>,
    /// The scrollbar's nudge count at the pin, which moves once the reader scrolls themselves.
    pub(super) nudges: u64,
}

#[derive(Clone)]
pub(super) struct ContextMenuState {
    pub(super) track: Track,
    pub(super) revision: u64,
    pub(super) position: Point<Pixels>,
}

/// The queue tab of the side panel: what plays before and after the song now playing, which a
/// drop of songs or files adds to and a drag reorders.
pub(crate) struct QueuePanel {
    queue: Entity<Queue>,
    playback: Entity<Playback>,
    context_menu: Option<ContextMenuState>,
    track_menu: ItemMenu,
    drop_gap: Option<usize>,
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
    /// Whether the panel stands in the workspace with its title, rather than in the fullscreen
    /// player.
    titled: bool,
    /// How far above the panel's bottom its scrollbar ends, clear of the fullscreen corner.
    bar_clearance: Pixels,
    /// Whether the queue is drawn anywhere. A hidden one leaves playback and the queue alone,
    /// and draws once as it shows again to catch up with them.
    visible: bool,
    /// What the render could not measure, which the layout of its frame asks another frame for.
    remeasure: Rc<Remeasure>,
}

impl QueuePanel {
    pub(super) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        visible: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&queue, |this, queue, cx| {
            let revision = queue.read(cx).revision();
            if this
                .context_menu
                .as_ref()
                .is_some_and(|menu| menu.revision != revision)
            {
                this.track_menu.reset(cx);
                this.context_menu = None;
            }
            this.redraw(cx);
        })
        .detach();
        cx.observe(&playback, |this, _, cx| this.redraw(cx))
            .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |this, _, cx| this.redraw(cx)).detach();
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            if this.context_menu.is_some() {
                this.redraw(cx);
            }
        })
        .detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |this, _, cx| this.redraw(cx))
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
            dragged_queue: None,
            scroll,
            scrollbar,
            past_len: 0,
            queue_track: None,
            anchor: true,
            queue_pin: None,
            titled: true,
            bar_clearance: Pixels::ZERO,
            visible,
            remeasure: Rc::default(),
        }
    }

    pub(super) fn strip(&mut self) {
        self.titled = false;
    }

    /// Says whether the queue is drawn anywhere, drawing it as it shows again.
    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.remeasure.asked.set(0);
            cx.notify();
        }
    }

    /// Draws the queue again for something it shows, but only while it is drawn anywhere.
    fn redraw(&mut self, cx: &mut Context<Self>) {
        if self.visible {
            cx.notify();
        }
    }

    pub(super) fn set_bar_clearance(&mut self, clearance: Pixels, cx: &mut Context<Self>) {
        if self.bar_clearance != clearance {
            self.bar_clearance = clearance;
            cx.notify();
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

    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    /// The floating return button of a fullscreen queue, which leaves it out of its own render.
    pub(super) fn perches(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let sections = self.playback.read(cx).shown_queue(cx).sections;
        self.recall(&sections, window, cx).into_iter().collect()
    }

    /// The controls that change this app's own queue, at the end of the panel's title row.
    fn controls(&self, sections: &Sections, cx: &mut Context<Self>) -> Div {
        let theme = *cx.theme();

        div()
            .flex()
            .items_center()
            .gap_1()
            // Only where a station exists to keep the queue going, and never under an internet
            // radio station, which has no end for it to follow.
            .when(
                Sonora::global(cx)
                    .session
                    .read(cx)
                    .features_of(Shelf::Streaming)
                    .has::<dyn Radio>()
                    && !self.playback.read(cx).listen_mode().live(),
                |this| {
                    this.child(
                        Button::new("toggle-radio")
                            .ghost()
                            .small()
                            .icon("icons/radio.svg")
                            .tooltip("queue-radio")
                            .aria_toggled(Toggled::from(self.playback.read(cx).suggesting()))
                            .tint(match self.playback.read(cx).radio() {
                                true => theme.primary,
                                false => theme.muted_foreground,
                            })
                            .disabled(!self.playback.read(cx).suggestions_allowed())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.playback
                                    .update(cx, |playback, cx| playback.toggle_radio(cx));
                            })),
                    )
                },
            )
            .child(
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
            .child(
                Button::new("clear-queue")
                    .ghost()
                    .small()
                    .label(t!("queue-clear"))
                    .tint(theme.muted_foreground)
                    .disabled(sections.upcoming == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue.update(cx, |queue, cx| queue.clear_upcoming(cx));
                    })),
            )
    }
    pub(super) fn set_gap(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        row: usize,
        from: Option<Spot>,
        cx: &mut Context<Self>,
    ) {
        let Some(gap) = drop_gap(bounds, position, row) else {
            return;
        };
        let gap = match from {
            Some(held) => (gap != held.index && gap != held.index + 1).then_some(gap),
            None => Some(gap),
        };
        if self.drop_gap != gap {
            self.drop_gap = gap;
            cx.notify();
        }
    }

    pub(super) fn enqueue(&mut self, pin: &Pin, gap: Option<usize>, cx: &mut Context<Self>) {
        self.playback
            .update(cx, |playback, cx| playback.enqueue_pin(pin, gap, cx));
    }

    pub(super) fn enqueue_paths(
        &mut self,
        paths: &[PathBuf],
        gap: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.playback.update(cx, |playback, cx| {
            playback.enqueue_paths(paths.to_vec(), gap, cx)
        });
    }

    /// Applies a drop anywhere on the queue at the gap the marker shows, since the marker reaches
    /// past a row into the header and spacing around it. A track moved within the queue stays put
    /// when no gap is marked, and a track dragged in from elsewhere then goes to the end. Files
    /// from another program go in at the marked gap, or at the end when none is marked.
    pub(super) fn land(&mut self, dropped: Dragged<'_>, cx: &mut Context<Self>) {
        let gap = self.drop_gap.take();
        match dropped {
            Dragged::Pin(dragged) => match (dragged.spot(QUEUE), gap) {
                (Some(held), Some(gap)) => self.queue.update(cx, |queue, cx| {
                    if queue.revision() == held.revision {
                        queue.move_upcoming_to_gap(held.index, gap, cx);
                    }
                }),
                (Some(_), None) => {}
                (None, gap) => self.enqueue(&dragged.pin, gap, cx),
            },
            Dragged::Paths(paths) => self.enqueue_paths(paths, gap, cx),
        }
        cx.notify();
    }

    /// Removes the dragged row only if it was released past the panel, away from any place that
    /// takes it, and still names the same occurrence in Sonora's queue.
    pub(super) fn remove_dragged(&mut self, cx: &mut Context<Self>) {
        let Some((spot, dragged)) = self.dragged_queue.take() else {
            return;
        };
        if !cx.has_active_drag() || !dragged.discards() {
            return;
        }
        let queue = self.queue.read(cx);
        if queue.revision() != spot.revision {
            return;
        }
        let Some(uid) = queue
            .uid(QueuePosition::Upcoming(spot.index))
            .map(str::to_owned)
        else {
            return;
        };
        self.playback
            .update(cx, |playback, cx| playback.remove_queued(&uid, cx));
    }

    pub(super) fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    pub(super) fn row(
        track: Track,
        index: usize,
        position: QueuePosition,
        queue_revision: u64,
        (look, listing): (RowLook, &state::QueueView),
        (place, total): (usize, usize),
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let RowLook {
            playing,
            drop_line,
            queued,
            remote,
            recommended,
        } = look;
        let theme = *cx.theme();
        let queue_index = position.upcoming().filter(|_| !remote);
        let uid = listing.uid(position, cx);
        let remote_pick = listing.remote_pick(position, cx);
        let play_uid = uid.clone();
        let press_pick = remote_pick.clone();
        let can_pick_remote = remote_pick.is_some();
        let press_uid = uid.clone();
        let current = position == QueuePosition::Current;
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
            .filter(|added| queued && !added.name.is_empty() && added.name != added.id);
        let mut about = match added {
            Some(added) => format!(
                "{}, {}",
                track.artists,
                t!("queue-added-by", name = added.name.as_str())
            ),
            None => track.artists.to_string(),
        };
        if recommended {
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
                        .text_size(theme.text(Text::Small))
                        .truncate(),
                    )
                    .when_some(added, |this, added| this.child(adder(added, &theme))),
            )
        })
        .tint(title)
        .when(track.explicit, Card::explicit)
        .when(recommended, Card::recommended)
        .when(station, |card| card.fallback("icons/radio.svg").stops())
        .when(!remote || current || can_pick_remote, |card| {
            card.play(
                playing,
                cx.listener(move |this, _, _, cx| {
                    this.playback
                        .update(cx, |playback, cx| match (remote, play_uid.as_deref()) {
                            (true, _) if current => playback.toggle_play(cx),
                            (true, _) => {
                                if let Some(pick) = &remote_pick {
                                    playback.jump_remote_queue(pick, cx);
                                }
                            }
                            (false, Some(uid)) => playback.play_queue(uid, cx),
                            _ => {}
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
        .when(!current && (!remote || press_pick.is_some()), |card| {
            card.press(cx.listener(move |this, _, _, cx| {
                if let Some(pick) = &press_pick {
                    this.playback
                        .update(cx, |playback, cx| playback.jump_remote_queue(pick, cx));
                } else if let Some(uid) = press_uid.as_deref() {
                    this.playback
                        .update(cx, |playback, cx| playback.play_queue(uid, cx));
                }
            }))
        })
        .when(queue_index.is_some(), |card| {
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
                        this.queue.update(cx, |queue, cx| {
                            if let Some(position) =
                                uid.as_deref().and_then(|uid| queue.position(uid))
                            {
                                queue.remove(position, cx);
                            }
                        });
                    })),
            )
        })
        .when_some(queue_index, |this, target| {
            this.on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    this.set_gap(
                        event.bounds,
                        event.event.position,
                        target,
                        event.drag(cx).spot(QUEUE),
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
            Some(index) => this.pin_from(pin, Spot::new(QUEUE, index).revision(queue_revision)),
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
            .when_some(drop_line, |this, edge| this.child(drop_marker(edge, cx)))
    }

    pub(super) fn menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let ContextMenuState {
            track, position, ..
        } = self.context_menu.clone()?;

        Some(
            Popup::new(position, self.track_menu.for_track(&track, cx))
                .on_close(cx.listener(|this, _, _, cx| this.dismiss_menu(cx))),
        )
    }

    /// The trip back to the now-playing row, or to the top while nothing is playing, once the
    /// queue has drifted far enough from it to want one.
    pub(super) fn recall(
        &self,
        sections: &Sections,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let goal = self.resting_offset(sections, window, cx)?;
        let tooltip = match sections.current {
            true => "queue-return-playing",
            false => "nav-return-top",
        };
        let perch = ui::return_to("queue-return-top", &self.scrollbar, goal, tooltip, cx)?;

        Some(raise_perch(self.titled, perch, cx))
    }

    pub(super) fn pin(&mut self, sections: &Sections, window: &Window, cx: &Context<Self>) {
        let Some(index) = sections.current_index() else {
            self.anchor = false;
            return;
        };

        let handle = self.scroll.0.borrow().base_handle.clone();
        if handle.bounds().size.height <= px(0.) {
            self.remeasure.wanted.set(true);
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
    pub(super) fn settle_pin(&mut self, sections: &Sections, cx: &App) {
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
    pub(super) fn pinned_offset(index: usize, window: &Window, cx: &App) -> Pixels {
        let row = snapped(cx.theme().metrics.list_row, window);
        row * index.saturating_sub(2) as f32
    }

    /// Where the queue rests once `pin` has placed the now-playing row, in scrolled pixels,
    /// clamped the way gpui clamps the list. Zero while nothing is playing, so a recall falls
    /// back to the top, and None before the list has been laid out.
    pub(super) fn resting_offset(
        &self,
        sections: &Sections,
        window: &Window,
        cx: &App,
    ) -> Option<Pixels> {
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
    pub(super) fn playing_from(
        &self,
        origin: &state::Origin,
        cx: &App,
    ) -> Option<(SharedString, Destination)> {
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
        };
        let name = match origin.whence {
            Whence::Saved => match Sonora::global(cx).library.read(cx).shape(Shelf::Streaming) {
                Shape::Saved => t!("library-liked-songs"),
                Shape::Catalog(_) => t!("nav-songs"),
            },
            Whence::Local => t!("nav-local"),
            Whence::Radio | Whence::CollectionRadio(_) => {
                t!("queue-from-radio", name = origin.name.as_deref()?)
            }
            Whence::Album | Whence::Playlist | Whence::Artist => origin.name.clone()?,
        };

        Some((name, place))
    }

    pub(super) fn rows(
        &self,
        listing: QueueView,
        sections: Sections,
        cx: &mut Context<Self>,
    ) -> gpui::UniformList {
        let remote = !listing.editable();
        let from = listing
            .origin(cx)
            .and_then(|origin| self.playing_from(&origin, cx));
        let drop_gap = self.drop_gap;
        let upcoming = sections.upcoming;
        let audible = listing.playing;
        // A uniform list only draws rows inside its padding, so the space under a see-through
        // player bar is made of blank rows, which keeps the songs scrolling under it drawn.
        let under = (bottom(self.titled, cx) / cx.theme().metrics.list_row).ceil() as usize;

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
                                .child(
                                    div()
                                        .faint(cx)
                                        .child(Label::new(t!("queue-from")).spoken("queue-from")),
                                )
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
                            remote,
                            recommended: listing.recommended(position, cx),
                        };
                        let place = track_place(&sections, position);
                        Self::row(
                            track,
                            index,
                            position,
                            revision,
                            (look, &listing),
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
        self.remeasure.wanted.set(false);
        self.scrollbar.read(cx).sync();
        let listing = self.playback.read(cx).shown_queue(cx);
        let sections = listing.sections.clone();
        let remote = !listing.editable();
        let empty = sections.is_empty();
        if !cx.has_active_drag() {
            self.drop_gap = None;
            self.dragged_queue = None;
        }

        if self.past_len != sections.past {
            self.past_len = sections.past;
            self.anchor = true;
        }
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

        let controls = (!remote).then(|| self.controls(&sections, cx));
        let panel = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    if this.drop_gap.take().is_some() {
                        cx.notify();
                    }
                    let dragged = event.drag(cx);
                    let spot = dragged
                        .spot(QUEUE)
                        .filter(|spot| !remote && this.queue.read(cx).revision() == spot.revision);
                    this.dragged_queue = spot.map(|spot| (spot, dragged.clone()));
                    dragged.mark_discard(
                        spot.is_some() && !event.bounds.contains(&event.event.position),
                    );
                }),
            )
            .when(!remote, |this| {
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
                PanelHeader::new(t!("queue-title"), self.titled)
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
                    .when(!remote, |this| {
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
                                    .bottom_inset(bottom(self.titled, cx))
                                    .bar_bottom(self.bar_clearance)
                                    .when(effects(), |this| {
                                        let under = match self.titled {
                                            true => Pixels::ZERO,
                                            false => px(FADE * 0.5),
                                        };
                                        // Beside a floating island the rows fade out at the foot
                                        // as the page does. The fullscreen queue keeps its own.
                                        let island = self.titled && PlayerBar::floating(window, cx);
                                        let under = match island {
                                            true => under.max(cx.theme().metrics.inset),
                                            false => under,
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
                    .when(self.titled, |this| {
                        this.children(self.recall(&sections, window, cx))
                    }),
            )
            .children(self.menu(cx));
        panel.child(self.remeasure.finish())
    }
}

/// The part of a queue row that names who queued the song: a bullet, their round picture or
/// initials, and "Added by NAME".
pub(super) fn adder(added: &Contributor, theme: &ui::Theme) -> Div {
    let face = theme.text(Text::Small) * ADDER_FACE;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(BULLET)
        .child(match &added.avatar {
            Some(image) => Avatar::new(Some(image.clone()))
                .size(face)
                .into_any_element(),
            None => Initials::new(added.name.clone(), face).into_any_element(),
        })
        .child(t!("queue-added-by", name = added.name.as_str()))
}

/// Where the song at `position` stands among every song the queue lists, counted from one and
/// leaving out the section headings, and how many songs that is.
pub(super) fn track_place(sections: &Sections, position: QueuePosition) -> (usize, usize) {
    let current = usize::from(sections.current);
    let before = match position {
        QueuePosition::Past(at) => at,
        QueuePosition::Current => sections.past,
        QueuePosition::Upcoming(at) => sections.past + current + at,
    };
    (before + 1, sections.past + current + sections.upcoming)
}

pub(super) fn source_link(name: SharedString, to: Destination, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    div()
        .id("queue-source")
        .role(Role::Link)
        .aria_label(name.clone())
        .min_w_0()
        .flex_shrink(1.)
        .truncate()
        .tails()
        .text_size(theme.text(Text::Small))
        .text_color(theme.muted_foreground)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|style| style.underline())
        .link(to)
        .child(ClippedText::new("name", name).perch(Perch::Above))
        .glowed_text(theme.muted_foreground, theme.foreground)
}
