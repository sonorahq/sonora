//! The panel beside the page, showing the queue, the lyrics sheet or the session members one
//! tab at a time. The queue and the sheet are entities of their own, which the panel holds and
//! shows by its tab.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;

use gpui::accesskit::Role;
use gpui::{
    AnyElement, App, Context, Div, Entity, Pixels, Render, SharedString, Window, canvas, div, px,
};
use i18n::t;
use state::{Playback, Queue, SideTab};
use ui::{ActiveTheme as _, Label, snapped};

use crate::chrome::Chrome;

mod queue;
mod sheet;
mod verse;

use queue::QueuePanel;
use sheet::LyricsSheet;

pub(crate) use sheet::VerseLook;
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
    title: SharedString,
    titled: bool,
    controls: Option<AnyElement>,
}

impl Aside {
    pub(crate) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        tab: SideTab,
        cx: &mut Context<Self>,
    ) -> Self {
        let queue_shown = tab == SideTab::Queue;
        let sheet_shown = tab == SideTab::Lyrics;
        let sheet_playback = playback.clone();

        Self {
            tab,
            titled: true,
            shown: true,
            queue: cx.new(|cx| QueuePanel::new(queue, playback, queue_shown, cx)),
            sheet: cx.new(|cx| LyricsSheet::new(sheet_playback, sheet_shown, cx)),
        }
    }

    /// Takes the title away, for the panel the fullscreen player shows.
    pub(crate) fn strip(&mut self, cx: &mut Context<Self>) {
        self.titled = false;
        self.queue.update(cx, |queue, _| queue.strip());
        self.sheet.update(cx, |sheet, _| sheet.strip());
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

    /// Ends the panel's scrollbars `clearance` above its bottom, so they stop short of a control
    /// floating over its foot. The rows and verses keep their place.
    pub(crate) fn set_bar_clearance(&mut self, clearance: Pixels, cx: &mut Context<Self>) {
        self.queue
            .update(cx, |queue, cx| queue.set_bar_clearance(clearance, cx));
        self.sheet
            .update(cx, |sheet, cx| sheet.set_bar_clearance(clearance, cx));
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
            // the members are never drawn here, but by `Members`
            SideTab::Members => false,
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

    /// The floating follow and return buttons of a fullscreen aside, which leaves them out of
    /// its own render. The fullscreen player draws them over the panel itself, so they stay
    /// above the visualizer it lays over the panel's text.
    pub(crate) fn perches(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        match self.tab {
            SideTab::Queue => self.queue.update(cx, |queue, cx| queue.perches(window, cx)),
            SideTab::Lyrics => self.sheet.update(cx, |sheet, cx| sheet.perches(cx)),
            SideTab::Members => Vec::new(),
        }
    }

    /// Tells the queue and the sheet whether each is drawn, which only the tab on show of a
    /// shown panel is.
    fn show_tab(&mut self, cx: &mut Context<Self>) {
        let (shown, tab) = (self.shown, self.tab);
        self.queue.update(cx, |queue, cx| {
            queue.set_visible(shown && tab == SideTab::Queue, cx)
        });
        self.sheet.update(cx, |sheet, cx| {
            sheet.set_visible(shown && tab == SideTab::Lyrics, cx)
        });
    }
}

impl Remeasure {
    /// Ends a render: clears the count of frames asked for once the render measured everything,
    /// and gives the element over the whole panel that, once its frame is laid out with room
    /// for the panel, asks for one more frame to measure what the render could not. It asks at
    /// most `REMEASURE` frames in a row, and none for a panel laid out with no room at all.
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
    fn new(title: SharedString, titled: bool) -> Self {
        Self {
            title,
            titled,
            controls: None,
        }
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
                this.child(Label::new(self.title).eyebrow())
            })
            .when(!self.titled, |this| {
                this.justify_end().pr(theme.metrics.control + px(8.))
            })
            .children(self.controls)
    }
}

impl Render for Aside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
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
            .map(|this| match self.tab {
                SideTab::Queue => this.child(self.queue.clone()),
                SideTab::Lyrics => this.child(self.sheet.clone()),
                SideTab::Members => this.when(self.titled, |this| {
                    this.child(PanelHeader::new(t!("members-title"), true))
                }),
            })
    }
}

/// Places a floating control the way every sidebar does in the workspace, or above the
/// fullscreen transport.
fn raise_perch(titled: bool, perch: Div, cx: &App) -> Div {
    match titled {
        true => Chrome::sidebar_perch(perch, cx),
        false => perch.bottom_16(),
    }
}

/// How far a panel's content runs under the player bar. Only workspace asides sit behind it,
/// while fullscreen keeps its own clearance.
fn bottom(titled: bool, cx: &App) -> Pixels {
    match titled {
        true => Chrome::bottom(cx),
        false => Pixels::ZERO,
    }
}
