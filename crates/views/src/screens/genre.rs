use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Pixels, Render, ScrollHandle, SharedString,
    WeakEntity, Window, div, px,
};
use i18n::t;
use state::{AppSettings, GenreDetails, Origin, Playback, Sonora};
use ui::{ActiveTheme as _, Mode, Popovers, Scrollbar, Scroller, Skeleton, Text, vacant};

use crate::chrome::{Chrome, Tool, Toolbar, Tooled, tools};
use crate::shared::cells::{self, Showing};
use crate::shared::shelves::{self, Directory, Shelves};
use crate::shared::trouble;
use music::GenreSection;

/// How wide the title skeleton reaches while the genre name is on its way.
const TITLE_SKELETON: Pixels = px(240.);
const STEADY: Pixels = px(0.5);
const SECTION: &str = "genre";

pub(crate) struct GenreView {
    detail: Entity<GenreDetails>,
    playback: Entity<Playback>,
    /// What the cards last drew of playback.
    showing: Showing,
    /// The sections the directory and the origins below were worked out from.
    sections: Rc<Vec<GenreSection>>,
    /// The sections as a See all directory, when they hold only subcategories.
    directory: Option<Rc<Directory>>,
    /// The collections the cards play.
    origins: Vec<Origin>,
    settings: Entity<AppSettings>,
    shelves: Entity<Shelves>,
    scrollbar: Entity<Scrollbar>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    mode: Mode,
    width: Pixels,
    me: WeakEntity<Self>,
}

impl GenreView {
    pub(crate) fn new(
        detail: Entity<GenreDetails>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = Sonora::global(cx).settings.clone();
        let mode = settings.read(cx).view_or(SECTION, Mode::Grid);
        let id = cx.entity_id();
        let shelves = cx.new(|_| Shelves::new("genre-shelf", id, playback.clone()));

        cx.observe(&detail, |this, _, cx| {
            this.shelves.update(cx, |shelves, _| shelves.reset());
            this.sift(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |this, playback, cx| {
            this.sift(cx);
            let current = Showing::of(&playback, &this.origins, cx);
            if this.showing != current {
                this.showing = current;
                cx.notify();
            }
        })
        .detach();
        cx.observe(&shelves, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let me = cx.entity();
        let toolbar = Toolbar::tooled(&me, cx);

        let mut view = Self {
            detail,
            showing: Showing::default(),
            playback,
            sections: Rc::default(),
            directory: None,
            origins: Vec::new(),
            settings,
            shelves,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            toolbar,
            popovers: Popovers::default(),
            mode,
            width: Pixels::ZERO,
            me: me.downgrade(),
        };
        view.sift(cx);
        view
    }

    /// Works out the directory and the cards' origins again once the sections are new.
    fn sift(&mut self, cx: &App) {
        let sections = self.detail.read(cx).sections();
        if Rc::ptr_eq(&sections, &self.sections) {
            return;
        }
        self.directory = Directory::of(&sections).map(Rc::new);
        self.origins = shelves::origins(&sections);
        self.showing = Showing::of(&self.playback, &self.origins, cx);
        self.sections = sections;
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.settings
            .update(cx, |settings, cx| settings.set_view(SECTION, mode, cx));
        cx.notify();
    }
}

impl Tooled for GenreView {
    fn toolbar(&self) -> Entity<Toolbar> {
        self.toolbar.clone()
    }

    fn tools(&self, _cx: &App) -> Vec<Tool> {
        let viewed = self.me.clone();

        let directory = self.directory.is_some();
        vec![
            tools::views(&self.popovers, self.mode, move |mode, cx| {
                viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
            })
            .shown(!directory),
        ]
    }
}

impl GenreView {
    /// The page a genre that did not load shows instead of its shelves. Opening the same genre
    /// again is the retry, since a failed load leaves the page empty.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.detail.read(cx).id()?.to_owned();
        let reason = match trouble::unreachable(&id, cx) {
            true => None,
            false => Some(self.detail.read(cx).error()?.to_owned()),
        };
        let detail = self.detail.clone();

        Some(
            trouble::lost(
                "genre-lost",
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| {
                    let id = id.clone();
                    detail.update(cx, |detail, cx| detail.open(&id, cx));
                },
                cx,
            )
            .size_full()
            .into_any_element(),
        )
    }
}

impl Render for GenreView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(failure) = self.failure(cx) {
            return div()
                .id("genre-failure")
                .role(Role::Alert)
                .flex()
                .flex_col()
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let theme = *cx.theme();
        let pad = theme.metrics.inset;
        let room = cells::content_width(window, pad * 2., cx);
        if (room - self.width).abs() >= STEADY {
            self.width = room;
        }

        self.sift(cx);
        let detail = self.detail.read(cx);
        let loading = detail.is_loading();
        let title = detail.name().map(str::to_owned);
        let sections = self.sections.clone();
        let empty = !loading && sections.is_empty();
        let (mode, width) = (self.mode, self.width);
        let shelves = match &self.directory {
            Some(directory) => vec![shelves::categories("genre-directory", directory, width, cx)],
            None => self
                .shelves
                .update(cx, |shelves, cx| match loading && sections.is_empty() {
                    true => shelves.pending(width, window, cx),
                    false => vec![shelves.render(sections, mode, width, window, cx)],
                }),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                Scroller::new("genre", &self.scrollbar)
                    .hold()
                    .bottom_inset(crate::chrome::Chrome::track_bottom(cx))
                    .top_inset(crate::chrome::Chrome::sheet_corners(cx).top_right)
                    .py(pad)
                    .map(|page| crate::chrome::Chrome::sides(pad, window, cx).pad(page))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_8()
                            .when(title.is_none() && loading, |this| {
                                this.child(
                                    Skeleton::new()
                                        .w(TITLE_SKELETON)
                                        .h(theme.text(Text::Display)),
                                )
                            })
                            .when_some(title, |this, title| {
                                let name = SharedString::from(title);
                                this.child(
                                    div()
                                        .id("genre-title")
                                        .role(Role::Heading)
                                        .aria_level(1)
                                        .aria_label(name.clone())
                                        .text_size(theme.text(Text::Display))
                                        .font_weight(FontWeight::BOLD)
                                        .child(name),
                                )
                            })
                            .when(empty, |this| {
                                let label = t!("genre-empty");
                                this.child(
                                    div()
                                        .id("genre-empty")
                                        .role(Role::Status)
                                        .aria_label(label.clone())
                                        .child(vacant(label, cx)),
                                )
                            })
                            .children(shelves),
                    ),
            )
            .into_any_element()
    }
}
