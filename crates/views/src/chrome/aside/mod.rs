//! The panel beside the page, showing the queue, the lyrics sheet or the session members one
//! tab at a time. The queue and the sheet keep their parts of the panel in modules of their own.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;

use gpui::accesskit::{Role, Toggled};
use gpui::{
    App, Bounds, Context, Div, DragMoveEvent, Entity, ExternalPaths, Pixels, Render, ScrollHandle,
    SpringState, Task, UniformListScrollHandle, Window, div, px,
};
use i18n::t;
use music::TrackId;
use music::features::Radio;
use state::{
    AppSettings, Lyrics, Playback, Queue, QueuePosition, QueueSections as Sections, Shelf, SideTab,
    Sonora,
};
use ui::{
    ActiveTheme as _, Button, DraggedPin, Label, Scrollbar, Scroller, Spot, Springs, snapped,
};

use crate::chrome::{Chrome, PlayerBar};
use crate::shared::effects;
use crate::shared::menus::ItemMenu;

mod queue;
mod sheet;
mod verse;

use queue::{ContextMenuState, Dragged, Pinned, QUEUE};
use sheet::{Credit, FADE, SheetLayout, Warm};
use verse::Wrapped;

pub(crate) use sheet::VerseLook;
pub(crate) use verse::{verse, verse_gap, verse_sizes};

pub(crate) struct Aside {
    queue: Entity<Queue>,
    playback: Entity<Playback>,
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    tab: SideTab,
    verse_bar: Entity<Scrollbar>,
    followed: Option<usize>,
    nudges: u64,
    pinned: bool,
    nudged: Option<std::time::Instant>,
    verse_of: Option<TrackId>,
    verse_take: u64,
    placing: bool,
    /// The verse the sheet was last put on without a glide, and the offset it was put at. While
    /// that verse is still the one followed, the sheet is put again whenever layout moves the
    /// place it belongs, since the rows only reach their final sizes a few frames after the
    /// sheet first shows.
    put: Option<(usize, Pixels)>,
    /// When the verses were last followed, which tells a sheet that was off screen for a while.
    drawn: std::time::Instant,
    /// How far the reader scrolled a plain sheet away from where the song puts it, which it
    /// keeps while it goes on scrolling at the song's pace.
    plain_shift: Pixels,
    /// Where a plain sheet scrolling with the song stood last frame, so a move between frames
    /// tells the reader's scroll apart from the sheet's own.
    plain_at: Option<Pixels>,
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
    titled: bool,
    /// How far above the panel's bottom its scrollbars end, clear of the fullscreen corner.
    bar_clearance: Pixels,
    aiming: bool,
    rested: Option<Pixels>,
    since: std::time::Instant,
    over: Option<Warm>,
    hovered: Option<Warm>,
    fading: Option<Warm>,
    linger: Option<Task<()>>,
    previous_active_line: Option<usize>,
    departing_line: Option<usize>,
    departed: std::time::Instant,
    arrived: std::time::Instant,
    arrival: u64,
    departure: u64,
    lyrics_wrap_width: Option<Pixels>,
    lyrics_wrap_size: Option<Pixels>,
    lyrics_wraps: HashMap<usize, Wrapped>,
    /// The fastest the karaoke fill may run through the shown lyrics, kept with the line count and
    /// last line start of the sheet it was worked out for.
    pace: Option<(usize, std::time::Duration, f32)>,
    lane_rooms: HashMap<usize, Pixels>,
    seen: Pixels,
    /// Whether the rows took new heights last frame, when the hold moved the scroll to keep the
    /// sheet in place. The rows do not lag behind that move, since the sheet did not slide.
    reflowed: bool,
    flying: bool,
    flew: bool,
    slid: std::time::Instant,
    drifts: HashMap<usize, SpringState>,
    pinning: Option<usize>,
    held: Option<Warm>,
    rising: Option<Warm>,
    sank: std::time::Instant,
    sinking: Option<Task<()>>,
    swept_frame: std::time::Instant,
    sweeping: Option<Task<()>>,
    showed: bool,
    resolving: bool,
    credit: Option<Credit>,
    /// Set once the sheet has been laid out, and taken by the next render, so rows are only stood
    /// in for while the bounds the scroll handle holds are the last frame's.
    laid: Rc<Cell<bool>>,
    /// What the render could not measure, which the layout of its frame asks another frame for.
    remeasure: Rc<Remeasure>,
    /// Whether the panel is drawn anywhere. A hidden one leaves the position, playback and the
    /// lyrics alone, and draws once as it shows again to catch up with them.
    shown: bool,
    sheet_layout: Option<SheetLayout>,
    /// Which rows this frame drew with nothing about them in motion, by row.
    settled: Vec<bool>,
    /// The same for the frame before, which the scroll handle's bounds describe.
    was_settled: Vec<bool>,
}

/// What a render of the panel found it could not measure yet, which the layout of the same frame
/// answers by asking for one more, a few times in a row at most.
#[derive(Default)]
struct Remeasure {
    /// Set by a render that found a list without bounds, and taken by the layout after it.
    wanted: Cell<bool>,
    /// How many frames in a row were asked for, cleared by a render that measured everything.
    asked: Cell<u8>,
}

impl Aside {
    pub(crate) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        tab: SideTab,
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
        // only the lyrics follow the position as it moves
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| {
            if this.tab == SideTab::Lyrics {
                this.redraw(cx);
            }
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |this, _, cx| this.redraw(cx)).detach();

        let me = cx.entity_id();
        let scroll = UniformListScrollHandle::new();
        let scrollbar =
            cx.new(|_| Scrollbar::new(scroll.0.borrow().base_handle.clone()).watching(me));
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            if this.context_menu.is_some() {
                this.redraw(cx);
            }
        })
        .detach();
        let lyrics = Sonora::global(cx).lyrics.clone();
        cx.observe(&lyrics, |this, _, cx| this.redraw(cx)).detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |this, _, cx| this.redraw(cx))
            .detach();
        let verse_bar = cx.new(|_| {
            Scrollbar::new(ScrollHandle::new())
                .spring(Springs::LYRICS_SCROLL)
                .watching(me)
        });

        Self {
            queue,
            playback,
            lyrics,
            settings,
            tab,
            verse_bar,
            followed: None,
            nudges: 0,
            pinned: true,
            nudged: None,
            verse_of: None,
            verse_take: 0,
            placing: false,
            put: None,
            drawn: std::time::Instant::now(),
            plain_shift: Pixels::ZERO,
            plain_at: None,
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
            aiming: false,
            rested: None,
            since: std::time::Instant::now(),
            over: None,
            hovered: None,
            fading: None,
            linger: None,
            previous_active_line: None,
            departing_line: None,
            departed: std::time::Instant::now(),
            arrived: std::time::Instant::now(),
            arrival: 0,
            departure: 0,
            lyrics_wrap_width: None,
            lyrics_wrap_size: None,
            lyrics_wraps: HashMap::new(),
            pace: None,
            lane_rooms: HashMap::new(),
            seen: px(0.),
            reflowed: false,
            flying: false,
            flew: true,
            slid: std::time::Instant::now(),
            drifts: HashMap::new(),
            pinning: None,
            held: None,
            rising: None,
            sank: std::time::Instant::now(),
            sinking: None,
            swept_frame: std::time::Instant::now(),
            sweeping: None,
            showed: false,
            resolving: false,
            credit: None,
            laid: Rc::new(Cell::new(false)),
            remeasure: Rc::default(),
            shown: true,
            sheet_layout: None,
            settled: Vec::new(),
            was_settled: Vec::new(),
        }
    }

    pub(crate) fn strip(&mut self) {
        self.titled = false;
    }

    /// Says whether the panel is drawn anywhere. A hidden one stops redrawing as the position,
    /// playback and the lyrics move, and draws as it shows again to catch up with them.
    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.remeasure.asked.set(0);
            cx.notify();
        }
    }

    /// Draws the panel again for something it shows, but only while it is drawn anywhere.
    fn redraw(&mut self, cx: &mut Context<Self>) {
        if self.shown {
            cx.notify();
        }
    }

    /// Ends the panel's scrollbars `clearance` above its bottom, so they stop short of a control
    /// floating over its foot. The rows and verses keep their place.
    pub(crate) fn set_bar_clearance(&mut self, clearance: Pixels, cx: &mut Context<Self>) {
        if self.bar_clearance != clearance {
            self.bar_clearance = clearance;
            cx.notify();
        }
    }

    /// Whether a track menu is open over the panel, which keeps the fullscreen chrome awake.
    pub(crate) fn menu_open(&self) -> bool {
        self.context_menu.is_some()
    }

    /// Whether the pointer is parked on the panel's scrollbar. Fullscreen
    /// reads this to keep its chrome awake while the reader holds it.
    pub(crate) fn scrollbar_active(&self, cx: &App) -> bool {
        match self.tab {
            SideTab::Lyrics => self.verse_bar.read(cx).hovered(),
            // the members are never drawn here, but by `Members`
            SideTab::Members => false,
            SideTab::Queue => self.scrollbar.read(cx).hovered(),
        }
    }

    pub(crate) fn show(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.forget_verse();
            self.anchor_verse();
        }
        self.anchor = true;
        cx.notify();
    }

    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    /// The panel's title and, over this app's own queue, the controls that change it. They go
    /// while another device has playback, since its queue is shown read only.
    fn header(
        &self,
        sections: &Sections,
        remote: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *cx.theme();

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .h(snapped(theme.metrics.header, window))
            // The title starts where the section labels under it do.
            .pl_4()
            .pr_2()
            .when(self.titled, |this| {
                this.child(
                    Label::new(match self.tab {
                        SideTab::Queue => t!("queue-title"),
                        SideTab::Lyrics => t!("lyrics-title"),
                        SideTab::Members => t!("members-title"),
                    })
                    .eyebrow(),
                )
            })
            .when(!self.titled, |this| {
                this.justify_end().pr(theme.metrics.control + px(8.))
            })
            .when(self.tab == SideTab::Queue && !remote, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        // Only where a station exists to keep the queue going, and never under
                        // an internet radio station, which has no end for it to follow.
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
                                        .aria_toggled(Toggled::from(
                                            self.playback.read(cx).suggesting(),
                                        ))
                                        .tint(match self.playback.read(cx).radio() {
                                            true => theme.primary,
                                            false => theme.muted_foreground,
                                        })
                                        .disabled(!self.playback.read(cx).suggestions_allowed())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.playback.update(cx, |playback, cx| {
                                                playback.toggle_radio(cx)
                                            });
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
                        ),
                )
            })
    }

    /// The floating follow and return buttons of a fullscreen aside, which leaves them out of
    /// its own render. The fullscreen player draws them over the panel itself, so they stay
    /// above the visualizer it lays over the panel's text.
    pub(crate) fn perches(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let sections = self.playback.read(cx).shown_queue(cx).sections;
        self.follow(cx)
            .into_iter()
            .chain(self.recall(&sections, window, cx))
            .collect()
    }

    /// Places floating controls the way every sidebar does in the workspace, or above the
    /// fullscreen transport.
    fn raised(&self, perch: Div, cx: &App) -> Div {
        match self.titled {
            true => Chrome::sidebar_perch(perch, cx),
            false => perch.bottom_16(),
        }
    }

    /// Only workspace asides sit behind the player bar; fullscreen keeps its own clearance.
    fn bottom(&self, cx: &App) -> Pixels {
        match self.titled {
            true => Chrome::bottom(cx),
            false => Pixels::ZERO,
        }
    }

    /// The part of the sheet's `view` above the player bar, which is where the sung line is
    /// pinned, so a translucent bar the sheet runs under does not lower the verses. It goes by
    /// where the bar stands rather than by `Chrome::bottom`, since `view` is last frame's layout
    /// and the two would disagree for a frame after the bar turns translucent.
    fn shown(&self, mut view: Bounds<Pixels>, window: &Window, cx: &App) -> Bounds<Pixels> {
        if !self.titled {
            return view;
        }
        let foot = window.viewport_size().height - PlayerBar::height(window, cx);
        view.size.height = (view.bottom().min(foot) - view.top()).max(Pixels::ZERO);
        view
    }
}

impl Render for Aside {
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
        if self.tab == SideTab::Queue {
            self.settle_pin(&sections, cx);
        }
        if self.anchor && self.tab == SideTab::Queue {
            self.pin(&sections, window, cx);
        }

        let aside = div()
            .id("aside")
            .role(Role::Complementary)
            .aria_label(match self.tab {
                SideTab::Queue => t!("queue-title"),
                SideTab::Lyrics => t!("lyrics-title"),
                SideTab::Members => t!("members-title"),
            })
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
                    let spot = dragged.spot(QUEUE).filter(|spot| {
                        !remote
                            && this.tab == SideTab::Queue
                            && this.queue.read(cx).revision() == spot.revision
                    });
                    this.dragged_queue = spot.map(|spot| (spot, dragged.clone()));
                    dragged.mark_discard(
                        spot.is_some() && !event.bounds.contains(&event.event.position),
                    );
                }),
            )
            .when(self.tab == SideTab::Queue && !remote, |this| {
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
            .when(self.titled || self.tab == SideTab::Queue, |this| {
                this.child(self.header(&sections, remote, window, cx))
            })
            .child(
                div()
                    .id("queue-drop")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(self.tab == SideTab::Queue && !remote, |this| {
                        this.on_drop(cx.listener(|this, dragged: &DraggedPin, _, cx| {
                            this.land(Dragged::Pin(dragged), cx)
                        }))
                        .on_drop(cx.listener(
                            |this, dragged: &ExternalPaths, _, cx| {
                                this.land(Dragged::Paths(dragged.paths()), cx)
                            },
                        ))
                    })
                    .when(self.tab == SideTab::Lyrics, |this| {
                        this.child(self.verses(window, cx)).child(self.witness())
                    })
                    .when(self.tab == SideTab::Queue && empty, |this| {
                        this.child(
                            Label::new(t!("queue-empty"))
                                .vacant()
                                .spoken("queue-empty")
                                .flex_1(),
                        )
                    })
                    .when(self.tab == SideTab::Queue && !empty, |this| {
                        this.child(
                            div().flex_1().min_h_0().child(
                                Scroller::listing("queue-rows", &self.scrollbar)
                                    .bottom_inset(self.bottom(cx))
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
                        this.children(self.follow(cx))
                            .children(self.recall(&sections, window, cx))
                    }),
            )
            .children(self.menu(cx));
        if !self.remeasure.wanted.get() {
            self.remeasure.asked.set(0);
        }
        aside.child(self.remeasurer())
    }
}
