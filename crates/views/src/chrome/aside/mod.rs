//! The panel beside the page, showing the queue, the lyrics sheet or the session members one
//! tab at a time. The queue and the sheet are entities of their own, which the panel holds and
//! shows by its tab.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;

use gpui::accesskit::Role;
use gpui::{AnyElement, App, Context, Div, Entity, Pixels, Render, Window, canvas, div, px};
use i18n::t;
use state::{Playback, Queue, SideTab};
use ui::{ActiveTheme as _, Label, snapped};

use crate::chrome::Chrome;

mod body;
mod interlude;
mod lead;
mod lettering;
mod placed;
mod queue;
mod rows;
mod sheet;
mod stirs;
mod verse;
mod words;

use queue::QueuePanel;
use sheet::LyricsSheet;

pub(crate) use sheet::{PerchMoved, VerseLook};
pub(crate) use verse::{verse, verse_gap, verse_sizes};

/// How many frames in a row a panel asks for to measure what its render could not.
const REMEASURE: u8 = 4;

/// The side panel: the queue or the lyrics sheet by its tab, under a title in the workspace.
pub(crate) struct Aside {
    tab: SideTab,
    titled: bool,
    /// Whether the panel is drawn anywhere, which decides whether the tab on show is.
    shown: bool,
    queue: Entity<QueuePanel>,
    sheet: Entity<LyricsSheet>,
}

/// Where and whether a panel is drawn, which the queue and the lyrics sheet each hold. Its
/// setters answer whether the panel has to draw again.
struct PanelFrame {
    /// Whether the panel stands in the workspace with its title, rather than in the fullscreen
    /// player.
    titled: bool,
    /// How far above the panel's bottom its scrollbar ends, clear of the fullscreen corner.
    bar_clearance: Pixels,
    /// Whether the controls of an untitled panel keep clear of the window controls at the
    /// fullscreen player's top right.
    corner: bool,
    /// Whether the panel is drawn anywhere. A hidden one leaves what it shows alone, and draws
    /// once as it shows again to catch up with it.
    visible: bool,
    /// What the render could not measure, which the layout of its frame asks another frame for.
    remeasure: Rc<Remeasure>,
}

/// What a render of a panel found it could not measure yet, which the layout of the same frame
/// answers by asking for one more, a few times in a row at most.
#[derive(Default)]
struct Remeasure {
    /// Set by a render that found a list without bounds, and taken by the layout after it.
    wanted: Cell<bool>,
    /// How many frames in a row were asked for, cleared by a render that measured everything.
    asked: Cell<u8>,
}

/// The title row of a panel, with `controls` at its end. Outside the workspace the panel has no
/// title and the controls keep clear of the corner button.
#[derive(IntoElement)]
struct PanelHeader {
    /// The Fluent key of the title, resolved only when the title is drawn.
    title: &'static str,
    titled: bool,
    /// Whether the controls of an untitled header keep clear of the corner button.
    corner: bool,
    controls: Option<AnyElement>,
}

impl Aside {
    /// A panel on `tab`, with its title in the workspace when `titled`, or without one in the
    /// fullscreen player.
    pub(crate) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        tab: SideTab,
        titled: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let queue_frame = PanelFrame::new(titled, tab == SideTab::Queue);
        let sheet_frame = PanelFrame::new(titled, tab == SideTab::Lyrics);
        let sheet = cx.new(|cx| LyricsSheet::new(&queue, playback.clone(), sheet_frame, cx));
        cx.subscribe(&sheet, |_, _, _: &PerchMoved, cx| cx.emit(PerchMoved))
            .detach();

        Self {
            tab,
            titled,
            shown: true,
            sheet,
            queue: cx.new(|cx| QueuePanel::new(queue, playback, queue_frame, cx)),
        }
    }

    /// Says whether the panel is drawn anywhere. A hidden one stops redrawing as the position,
    /// playback and the lyrics move, and draws as it shows again to catch up with them.
    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        self.show_tab(cx);
        cx.notify();
    }

    /// Says whether the controls of the untitled panel keep clear of the fullscreen player's
    /// top right corner, which a panel in a window of its own has no need to.
    pub(crate) fn clear_corner(&mut self, corner: bool, cx: &mut Context<Self>) {
        self.reframe(cx, |frame, _| frame.set_corner(corner));
    }

    /// Ends the panel's scrollbars `clearance` above its bottom, so they stop short of a control
    /// floating over its foot. The rows and verses keep their place.
    pub(crate) fn set_bar_clearance(&mut self, clearance: Pixels, cx: &mut Context<Self>) {
        self.reframe(cx, |frame, _| frame.set_bar_clearance(clearance));
    }

    /// Whether a track menu is open over the panel, which keeps the fullscreen chrome awake.
    pub(crate) fn menu_open(&self, cx: &App) -> bool {
        self.queue.read(cx).menu_open()
    }

    /// Whether the pointer is parked on the panel's scrollbar. Fullscreen
    /// reads this to keep its chrome awake while the reader holds it.
    pub(crate) fn scrollbar_active(&self, cx: &App) -> bool {
        match self.tab {
            SideTab::Lyrics => self.sheet.read(cx).scrollbar_active(cx),
            // the others are never drawn here, but by `Members`, `Comments` and `Friends`
            SideTab::Members | SideTab::Comments | SideTab::Friends => false,
            SideTab::Queue => self.queue.read(cx).scrollbar_active(cx),
        }
    }

    pub(crate) fn show(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.sheet.update(cx, |sheet, cx| sheet.refollow(cx));
        }
        self.queue.update(cx, |queue, cx| queue.anchor(cx));
        self.show_tab(cx);
        cx.notify();
    }

    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.queue.update(cx, |queue, cx| queue.dismiss(cx));
    }

    /// The floating follow or return button of a fullscreen aside, which leaves it out of its
    /// own render. The fullscreen player draws it over the panel itself, so it stays above the
    /// visualizer it lays over the panel's text.
    pub(crate) fn perch(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        match self.tab {
            SideTab::Queue => self.queue.read(cx).recall(window, cx),
            SideTab::Lyrics => self.sheet.update(cx, |sheet, cx| sheet.follow(cx)),
            SideTab::Members | SideTab::Comments | SideTab::Friends => None,
        }
    }

    /// Tells the queue and the sheet whether each is drawn, which only the tab on show of a
    /// shown panel is.
    fn show_tab(&mut self, cx: &mut Context<Self>) {
        let (shown, tab) = (self.shown, self.tab);
        self.reframe(cx, |frame, of| frame.set_visible(shown && tab == of));
    }

    /// Changes the frames of the queue and the sheet, each with its own tab, and draws again
    /// every panel whose frame `change` says it moved.
    fn reframe(&self, cx: &mut Context<Self>, change: impl Fn(&mut PanelFrame, SideTab) -> bool) {
        self.queue.update(cx, |queue, cx| {
            if change(&mut queue.panel, SideTab::Queue) {
                cx.notify();
            }
        });
        self.sheet.update(cx, |sheet, cx| {
            if change(&mut sheet.panel, SideTab::Lyrics) {
                cx.notify();
            }
        });
    }
}

impl PanelFrame {
    fn new(titled: bool, visible: bool) -> Self {
        Self {
            titled,
            bar_clearance: Pixels::ZERO,
            corner: !titled,
            visible,
            remeasure: Rc::default(),
        }
    }

    /// Says whether the panel is drawn anywhere, and answers true as it shows again, when it has
    /// to draw to catch up.
    fn set_visible(&mut self, visible: bool) -> bool {
        if self.visible == visible {
            return false;
        }
        self.visible = visible;
        if visible {
            self.remeasure.asked.set(0);
        }
        visible
    }

    /// Draws the panel again for something it shows, but only while it is drawn anywhere.
    fn redraw<T: 'static>(&self, cx: &mut Context<T>) {
        if self.visible {
            cx.notify();
        }
    }

    /// Ends the panel's scrollbar `clearance` above its bottom, and answers whether that moved it.
    fn set_bar_clearance(&mut self, clearance: Pixels) -> bool {
        if self.bar_clearance == clearance {
            return false;
        }
        self.bar_clearance = clearance;
        true
    }

    /// Keeps the untitled header's controls clear of the corner or not, and answers whether that
    /// moved them.
    fn set_corner(&mut self, corner: bool) -> bool {
        if self.corner == corner {
            return false;
        }
        self.corner = corner;
        true
    }

    /// Places a floating control the way every sidebar does in the workspace, or above the
    /// fullscreen transport.
    fn raise_perch(&self, perch: Div, cx: &App) -> Div {
        match self.titled {
            true => Chrome::sidebar_perch(perch, cx),
            false => perch.bottom_16(),
        }
    }

    /// How far the panel's content runs under the player bar. Only workspace asides sit behind
    /// it, while fullscreen keeps its own clearance.
    fn bottom(&self, cx: &App) -> Pixels {
        match self.titled {
            true => Chrome::bottom(cx),
            false => Pixels::ZERO,
        }
    }
}

impl Remeasure {
    /// Ends a render with the element over the whole panel that asks for one more frame, once
    /// laid out with room, to measure what the render could not, at most `REMEASURE` in a row.
    fn finish(self: &Rc<Self>) -> impl IntoElement {
        if !self.wanted.get() {
            self.asked.set(0);
        }
        let remeasure = self.clone();
        canvas(
            move |bounds, window, _| {
                let asked = remeasure.asked.get();
                if remeasure.wanted.take() && !bounds.is_empty() && asked < REMEASURE {
                    remeasure.asked.set(asked + 1);
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

impl PanelHeader {
    fn new(title: &'static str) -> Self {
        Self {
            title,
            titled: true,
            corner: false,
            controls: None,
        }
    }

    /// Leaves the title out unless `titled`, for the panel the fullscreen player shows.
    fn titled(mut self, titled: bool) -> Self {
        self.titled = titled;
        self
    }

    fn corner(mut self, corner: bool) -> Self {
        self.corner = corner;
        self
    }

    fn controls(mut self, controls: impl IntoElement) -> Self {
        self.controls = Some(controls.into_any_element());
        self
    }
}

impl RenderOnce for PanelHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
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
                this.child(Label::new(i18n::lookup(self.title, None)).eyebrow())
            })
            .when(!self.titled, |this| {
                this.justify_end()
                    .when(self.corner, |this| this.pr(theme.metrics.control + px(8.)))
            })
            .children(self.controls)
    }
}

impl gpui::EventEmitter<PerchMoved> for Aside {}

impl Render for Aside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("aside")
            .role(Role::Complementary)
            .aria_label(match self.tab {
                SideTab::Queue => t!("queue-title"),
                SideTab::Lyrics => t!("lyrics-title"),
                SideTab::Members => t!("members-title"),
                SideTab::Comments => t!("comments-title"),
                SideTab::Friends => t!("friends-title"),
            })
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .map(|this| match self.tab {
                SideTab::Queue => this.child(self.queue.clone()),
                SideTab::Lyrics => this.child(self.sheet.clone()),
                SideTab::Members => this.when(self.titled, |this| {
                    this.child(PanelHeader::new("members-title"))
                }),
                SideTab::Comments => this.when(self.titled, |this| {
                    this.child(PanelHeader::new("comments-title"))
                }),
                SideTab::Friends => this.when(self.titled, |this| {
                    this.child(PanelHeader::new("friends-title"))
                }),
            })
    }
}
