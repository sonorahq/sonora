use gpui::prelude::*;
use gpui::{App, Context, Entity, Pixels, Render, StyleRefinement, Window, div, px};
use state::{AppSettings, Detail, Playback, Queue, SideTab, Sonora};
use ui::{ActiveTheme as _, Entrance, MIN_CONTENT, Panel, Room, Side, Veiled as _};

use crate::chrome::{Aside, Comments, Members, TransitionEditorView};

const MIN_WIDTH: Pixels = px(240.);
const MAX_WIDTH: Pixels = px(560.);

fn fills_content(width: Pixels) -> bool {
    !Room::of(width).fits(Room::Wide)
}

/// The right sidebar: the queue and the lyrics, which share one view, the members of the
/// session or Jam the listener is in, and the comments on the song playing.
pub(crate) struct SidebarRight {
    aside: Entity<Aside>,
    members: Entity<Members>,
    transition: Option<Entity<TransitionEditorView>>,
    comments: Entity<Comments>,
    settings: Entity<AppSettings>,
    width: Pixels,
    open: bool,
    tab: SideTab,
    resize: super::SidebarResize,
    /// The entrance of the tab the open sidebar just switched to, the one a page makes as the
    /// listener moves to it, while it plays.
    entrance: Option<Entrance>,
}

impl SidebarRight {
    pub(crate) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let width = px(settings.read(cx).sidebar_right_width()).clamp(MIN_WIDTH, MAX_WIDTH);
        let open = settings.read(cx).sidebar_right_open();
        let tab = settings.read(cx).sidebar_right_tab();
        // the shared view starts on the queue while the members or the comments are what shows
        let shown = match tab {
            SideTab::Members | SideTab::Comments => SideTab::Queue,
            tab => tab,
        };
        let aside = cx.new(|cx| Aside::new(queue, playback, shown, true, cx));
        let members = cx.new(Members::new);
        let comments = cx.new(Comments::new);
        cx.observe(&settings, |this, settings, cx| {
            if this.tab != SideTab::Lyrics || settings.read(cx).lyrics_enabled() {
                return;
            }
            this.tab = SideTab::Queue;
            if this.open {
                this.enter(cx);
            }
            this.aside
                .update(cx, |aside, cx| aside.show(SideTab::Queue, cx));
            settings.update(cx, |settings, cx| {
                settings.set_sidebar_right_tab(SideTab::Queue, cx)
            });
            cx.notify();
        })
        .detach();

        let sidebar = Self {
            aside,
            members,
            transition: None,
            comments,
            settings,
            width,
            open,
            tab,
            resize: Default::default(),
            entrance: None,
        };
        sidebar.attend(cx);
        sidebar
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// The editor is a temporary sidebar mode, keeping the listener's selected tab underneath.
    pub(crate) fn edit_playlist_transitions(
        &mut self,
        detail: Entity<Detail>,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| TransitionEditorView::new(detail, cx));
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        self.transition = Some(editor);
        cx.notify();
    }

    /// Lets the workspace put the editor on its sheet when expanded or the sidebar won't fit.
    pub(crate) fn expanded_transition(
        &self,
        window: &Window,
        cx: &App,
    ) -> Option<Entity<TransitionEditorView>> {
        let editor = self.transition.as_ref()?;
        let view = editor.read(cx);
        (view.opened(cx) && (view.expanded(cx) || !Self::available(window))).then(|| editor.clone())
    }

    fn editing(&self, cx: &App) -> bool {
        self.transition
            .as_ref()
            .is_some_and(|editor| editor.read(cx).opened(cx))
    }

    /// Closes an open editor so a sidebar command acts on the tab beneath it, and says whether
    /// one was open.
    fn leave_editor(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.editing(cx) {
            return false;
        }
        if let Some(editor) = self.transition.clone() {
            editor.update(cx, |editor, cx| editor.close(cx));
        }
        cx.notify();
        true
    }

    pub(crate) fn slides(&self) -> usize {
        self.resize.slides
    }

    /// How wide the sidebar is when it shows, whether or not it shows now.
    pub(crate) fn breadth(&self) -> Pixels {
        self.resize.panel.unwrap_or(self.width)
    }

    /// Takes the width the workspace shows this frame, so the sidebar keeps drawing until a
    /// slide or drag is over.
    pub(crate) fn present(&mut self, shown: Pixels, target: Pixels, cx: &mut Context<Self>) {
        if self.resize.present(shown, target, MIN_WIDTH) {
            cx.notify();
        }
    }

    pub(crate) fn available(window: &Window) -> bool {
        !fills_content(window.viewport_size().width)
    }

    pub(crate) fn covers_content(&self, _window: &Window) -> bool {
        false
    }

    pub(crate) fn occupied_width(&self, window: &Window, cx: &App) -> Pixels {
        match (self.open || self.editing(cx))
            && Self::available(window)
            && self.expanded_transition(window, cx).is_none()
        {
            false => Pixels::ZERO,
            true => self.reserved_width(window, cx),
        }
    }

    /// The width the left sidebar has to leave free for this one. It counts an open sidebar
    /// even while the window is too narrow to show it, so the left sidebar collapses first and
    /// stays collapsed when this one hides in turn.
    pub(crate) fn reserved_width(&self, window: &Window, cx: &App) -> Pixels {
        match (self.open || self.editing(cx)) && self.expanded_transition(window, cx).is_none() {
            false => Pixels::ZERO,
            true => self.resize.drag.unwrap_or(self.width),
        }
    }

    /// Ends an edge drag. One let go of at zero closes the sidebar and keeps its saved width,
    /// and any other width is saved.
    pub(crate) fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(width) = self.resize.drag.take() else {
            return;
        };
        if width == Pixels::ZERO {
            self.close(cx);
        } else {
            self.width = width;
            self.persist(cx);
            cx.notify();
        }
        cx.refresh_windows();
    }

    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        // A shown editor hides with the sidebar it fills.
        if self.leave_editor(cx) {
            if self.open {
                self.close(cx);
            }
            return;
        }
        self.open = !self.open;
        self.resize.slides += 1;
        if self.open && matches!(self.tab, SideTab::Queue | SideTab::Lyrics) {
            let tab = self.tab;
            self.aside.update(cx, |aside, cx| aside.show(tab, cx));
        }
        self.remember(cx);
        cx.notify();
    }

    pub(crate) fn show(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if tab == SideTab::Lyrics && !self.settings.read(cx).lyrics_enabled() {
            return;
        }
        // The editor covered the tab asked for, so leaving it is what shows that tab.
        if self.leave_editor(cx) && self.open && self.tab == tab {
            return;
        }
        if self.open && self.tab == tab {
            self.close(cx);
            return;
        }
        if self.tab != tab {
            self.settings
                .update(cx, |settings, cx| settings.set_sidebar_right_tab(tab, cx));
        }
        if matches!(tab, SideTab::Queue | SideTab::Lyrics) {
            self.aside.update(cx, |aside, cx| aside.show(tab, cx));
        }
        // A sidebar that opens on the tab slides out with it instead.
        if self.open && self.tab != tab {
            self.enter(cx);
        }
        self.tab = tab;
        if !self.open {
            self.resize.slides += 1;
        }
        self.open = true;
        self.remember(cx);
        cx.notify();
    }

    /// Shows `tab`, and leaves the sidebar open when it already shows it, where `show` would
    /// close it.
    pub(crate) fn reveal(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if self.open && self.tab == tab && !self.editing(cx) {
            return;
        }
        self.show(tab, cx);
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.aside.update(cx, |aside, cx| aside.dismiss(cx));
        if self.open {
            self.resize.slides += 1;
        }
        self.open = false;
        self.remember(cx);
        cx.notify();
    }

    /// Starts the entrance over the tab just switched to, unless the listener reduces motion.
    fn enter(&mut self, cx: &App) {
        self.entrance = (!cx.reduce_motion()).then(Entrance::start);
    }

    /// How much of the tab just switched to is still hidden, from 1 as the switch starts to 0
    /// once its entrance ends. It asks for another frame while the entrance runs.
    fn hidden(&mut self, window: &mut Window, cx: &App) -> f32 {
        let Some(entrance) = self.entrance else {
            return 0.;
        };
        if cx.reduce_motion() || !entrance.running() {
            self.entrance = None;
            return 0.;
        }
        window.request_animation_frame();
        entrance.hidden()
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let open = self.open;
        self.settings
            .update(cx, |settings, cx| settings.set_sidebar_right_open(open, cx));
        self.attend(cx);
    }

    /// Tells the comments whether their panel shows, so they load only while it does.
    fn attend(&self, cx: &mut App) {
        let shown = self.open && self.tab == SideTab::Comments;
        Sonora::global(cx)
            .comments
            .clone()
            .update(cx, |comments, cx| comments.want(shown, cx));
    }

    fn persist(&self, cx: &mut Context<Self>) {
        let width = self.width / px(1.);
        self.settings.update(cx, |settings, cx| {
            settings.set_sidebar_right_width(width, cx)
        });
    }
}

impl Render for SidebarRight {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.expanded_transition(window, cx).is_some()
            || (!(self.open || self.editing(cx)) || !Self::available(window))
                && self.resize.shown == Pixels::ZERO
        {
            return div().into_any_element();
        }

        let theme = *cx.theme();
        let foot = super::foot_radius(window, cx);
        // The tab switched to enters the way a page does: a scrim of the sidebar's own colour
        // fades off it, so the queue and lyrics stay cached. A see-through window has no such
        // colour, so there the tab carries the fade itself and is drawn uncached while it runs,
        // since a cached view replays the opacity it was first painted with.
        let hidden = self.hidden(window, cx);
        let dissolving = theme.transparent && hidden > 0.;
        let tab = match &self.transition {
            Some(editor) if editor.read(cx).opened(cx) => editor.clone().into_any_element(),
            _ if self.tab == SideTab::Comments => self.comments.clone().into_any_element(),
            _ if self.tab == SideTab::Members => self.members.clone().into_any_element(),
            _ if dissolving => self.aside.clone().into_any_element(),
            // The lyrics sheet redraws on its own while a song plays, which leaves the sidebar
            // and the workspace around it be.
            _ => self
                .aside
                .clone()
                .cached(StyleRefinement::default().size_full())
                .when(self.tab == SideTab::Lyrics, |this| this.island())
                .into_any_element(),
        };

        Panel::new("sidebar-right", Side::Right, self.breadth())
            .limits(Pixels::ZERO, MAX_WIDTH)
            .reach(super::cap(MIN_WIDTH, MAX_WIDTH, MIN_CONTENT, window))
            .grip_above(super::Chrome::bottom(cx))
            .clears_neighbour_scrollbar()
            .on_resize(cx.listener(|this, width: &Pixels, _, cx| {
                this.resize
                    .drag_to(*width, this.width, Pixels::ZERO, MIN_WIDTH);
                cx.notify();
            }))
            // It lies on the chrome beside the page's sheet, which draws the only edge between
            // them. Under a see-through window the workspace lays its fill before the sheet, so a
            // blur at the sheet's edge finds the sidebar there rather than the desktop.
            .when(!theme.transparent, |this| this.bg(theme.sidebar))
            .rounded_br(foot)
            .border_color(gpui::transparent_black())
            .child(
                div()
                    .relative()
                    .size_full()
                    .min_h_0()
                    .when(hidden > 0., |this| this.overflow_hidden())
                    .child(
                        div()
                            .size_full()
                            // At rest the tab is drawn bare, outside any layer, so whatever
                            // frosts in it keeps its backdrop.
                            .when(hidden > 0., |this| match theme.transparent {
                                true => this.entering(hidden),
                                false => this.veiled(hidden),
                            })
                            .child(tab),
                    )
                    .when(hidden > 0. && !theme.transparent, |this| {
                        this.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded_br(foot)
                                .bg(theme.sidebar)
                                .opacity(hidden),
                        )
                    }),
            )
            .into_any_element()
    }
}
