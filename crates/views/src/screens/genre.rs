use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, Pixels, Render, ScrollHandle, SharedString, WeakEntity,
    Window, div, px,
};
use i18n::t;
use state::{AppSettings, BrowsePage, GenreDetails, Playback, Sonora};
use ui::{
    ActiveTheme as _, Emphasis, Emphasized as _, Label, Mode, Popovers, Scrollbar, Skeleton,
    Steady, Text,
};

use crate::chrome::{Chrome, Tool, Toolbar, Tooled, tools};
use crate::shared::cards;
use crate::shared::page::Page;
use crate::shared::shelves::{self, CardRail, SPARSE, Shelves};
use crate::shared::trouble;
use music::{Featured, Genre, GenreItem, GenreSection};

/// How wide the title skeleton reaches while the genre name is on its way.
const TITLE_SKELETON: Pixels = px(240.);
const SECTION: &str = "genre";

pub(crate) struct GenreView {
    detail: Entity<GenreDetails>,
    settings: Entity<AppSettings>,
    shelves: Entity<Shelves>,
    playback: Entity<Playback>,
    scrollbar: Entity<Scrollbar>,
    toolbar: Entity<Toolbar>,
    popovers: Popovers,
    mode: Mode,
    width: Steady,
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
        let shelves = cx.new(|_| Shelves::new("genre-shelf", playback.clone()));

        cx.observe(&detail, |this, _, cx| {
            this.shelves.update(cx, |shelves, _| shelves.reset());
            // Whether the page has a view toggle is known only once it has loaded.
            this.toolbar.update(cx, |toolbar, cx| toolbar.rest(cx));
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        cx.observe(&shelves, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let me = cx.entity();
        let toolbar = Toolbar::tooled(&me, cx);

        Self {
            detail,
            settings,
            shelves,
            playback,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            toolbar,
            popovers: Popovers::default(),
            mode,
            width: Steady::default(),
            me: me.downgrade(),
        }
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

    fn tools(&self, cx: &App) -> Vec<Tool> {
        let viewed = self.me.clone();

        let directory = category_directory(&self.detail.read(cx).sections()).is_some();
        vec![
            tools::views(
                &self.popovers,
                self.mode,
                move |mode, cx| {
                    viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
                },
                cx,
            )
            .shown(!directory),
        ]
    }
}

impl GenreView {
    /// The picks the page leads with, as one rail of larger cards that each wear the
    /// provider's badge over their title. Nothing on a page that leads with nothing.
    fn featured(&self, width: Pixels, cx: &Context<Self>) -> Option<AnyElement> {
        let count = self.detail.read(cx).featured().len();
        if count == 0 {
            return None;
        }
        let drawn = self.me.clone();
        let rail = CardRail::new("genre-featured", 0, t!("genre-featured"), width)
            .featured()
            .cards(count, move |position, _, cx| {
                let view = drawn.upgrade()?;
                let held = view.read(cx);
                let pick = held.detail.read(cx).featured().get(position)?;
                let card =
                    cards::item_card(("genre-featured", position), &pick.item, &held.playback, cx);
                // The badge would stand in for what a reader hears after the title, so both
                // are read: the badge, then who the pick is by.
                Some(
                    card.eyebrow(pick.badge.clone())
                        .description(described(pick)),
                )
            });

        // The rail reaches through the page edges, the way the shelves under it do.
        Some(
            div()
                .mx(-cx.theme().metrics.inset)
                .child(rail)
                .into_any_element(),
        )
    }

    /// The page a genre that did not load shows instead of its shelves. Opening the same genre
    /// again is the retry, since a failed load leaves the page empty.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let page = self.detail.read(cx).page()?.to_owned();
        let reason = match trouble::unreachable(page.shelf(), cx) {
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
                    let page = page.clone();
                    detail.update(cx, |detail, cx| detail.open(&page, cx));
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
        let room = Page::content_width(window, pad * 2., cx);
        self.width.follow(room);

        let (mode, width) = (self.mode, self.width.get());
        let featured = self.featured(width, cx);
        let detail = self.detail.read(cx);
        let loading = detail.is_loading();
        let picks = detail.page() == Some(&BrowsePage::Picks);
        // The editors' page has no name of its own, so it takes the one its panel item has.
        let title = match picks {
            true => Some(t!("nav-new")),
            false => detail
                .name()
                .map(|name| SharedString::from(name.to_owned())),
        };
        let sections = detail.sections();
        let empty = !loading && sections.is_empty() && detail.featured().is_empty();
        // A provider whose picks are only a shelf or two shows what they hold in full, and a
        // home shelf opened as a page is there to be seen whole.
        let whole = match detail.page() {
            Some(BrowsePage::Picks) => sections.len() <= SPARSE,
            Some(BrowsePage::Shelf(_)) => true,
            _ => false,
        };
        let shelves = match category_directory(&sections) {
            Some(categories) => vec![shelves::plates(
                "genre-directory",
                Rc::new(categories),
                width,
                window,
                cx,
            )],
            None => self
                .shelves
                .update(cx, |shelves, cx| match loading && sections.is_empty() {
                    true => shelves.pending(width, window, cx),
                    false => {
                        shelves.whole(whole);
                        vec![shelves.render(sections, mode, width, window, cx)]
                    }
                }),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                Page::new("genre", &self.scrollbar)
                    .hold()
                    .side(pad)
                    .py(pad)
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
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_4()
                                        .child(
                                            Label::new(title)
                                                .heading("genre-title", 1)
                                                .text_size(theme.text(Text::Display))
                                                .emphasis(Emphasis::Title),
                                        )
                                        .child(self.toolbar.clone()),
                                )
                            })
                            .when(empty, |this| {
                                this.child(
                                    Label::new(t!("genre-empty")).vacant().status("genre-empty"),
                                )
                            })
                            .children(featured)
                            .children(shelves),
                    ),
            )
            .into_any_element()
    }
}

/// What a screen reader reads after a featured pick's title: its badge, then the artist of an
/// album or the owner of a playlist.
fn described(pick: &Featured) -> SharedString {
    let by = match &pick.item {
        GenreItem::Album(album) => Some(album.artists.as_str()),
        GenreItem::Playlist(playlist) => Some(playlist.owner.as_str()),
        _ => None,
    };
    match by.filter(|by| !by.is_empty()) {
        Some(by) => SharedString::from(format!("{}, {by}", pick.badge)),
        None => SharedString::from(pick.badge.clone()),
    }
}

/// A directory from See all contains only subcategories, which are easier to scan together.
fn category_directory(sections: &[GenreSection]) -> Option<Vec<Genre>> {
    if sections.is_empty() {
        return None;
    }
    sections
        .iter()
        .flat_map(|section| &section.items)
        .map(|item| match item {
            GenreItem::Genre(genre) => Some(genre.clone()),
            _ => None,
        })
        .collect()
}
