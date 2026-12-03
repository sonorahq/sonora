use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Pixels, Render, ScrollHandle, SharedString,
    WeakEntity, Window, div, px,
};
use i18n::t;
use state::{AppSettings, GenreDetails, Playback, Sonora};
use std::rc::Rc;
use ui::{ActiveTheme as _, Mode, Popovers, Scrollbar, Scroller, Skeleton, Text, vacant};

use crate::chrome::{Chrome, Tool, Toolbar, Tooled, tools};
use crate::shared::cards;
use crate::shared::cells;
use crate::shared::shelves::{self, Rail, RailSpec, Shelves};
use crate::shared::trouble;
use music::{Genre, GenreItem, GenreSection};

/// The most shelves a New page can have and still show each of them whole. Past that the page
/// is long enough already, and its shelves scroll sideways like any other's.
const SPARSE: usize = 2;
/// How wide the title skeleton reaches while the genre name is on its way.
const TITLE_SKELETON: Pixels = px(240.);
const STEADY: Pixels = px(0.5);
const SECTION: &str = "genre";

pub(crate) struct GenreView {
    detail: Entity<GenreDetails>,
    settings: Entity<AppSettings>,
    shelves: Entity<Shelves>,
    playback: Entity<Playback>,
    /// The rail of the picks a page leads with, above its shelves.
    featured: Rail,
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
            featured: Rail::new(id),
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            toolbar,
            popovers: Popovers::default(),
            mode,
            width: Pixels::ZERO,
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
            tools::views(&self.popovers, self.mode, move |mode, cx| {
                viewed.update(cx, |view, cx| view.set_mode(mode, cx)).ok();
            })
            .shown(!directory),
        ]
    }
}

impl GenreView {
    /// The picks the page leads with, as one rail of larger cards that each wear the
    /// provider's badge over their title. Nothing on a page that leads with nothing.
    fn featured(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.detail.read(cx).featured().len();
        if count == 0 {
            return None;
        }
        let (tile, columns) = shelves::featured_layout(self.width, window);
        self.featured.sync();
        let weak = cx.entity().downgrade();
        let notify: Rc<dyn Fn(&mut App)> = Rc::new(move |cx: &mut App| {
            weak.update(cx, |_, cx| cx.notify()).ok();
        });
        let drawn = self.me.clone();

        Some(self.featured.render(
            RailSpec {
                tag: "genre-featured",
                place: 0,
                title: t!("genre-featured"),
                count,
                tile,
                columns,
                eyebrow: true,
            },
            window,
            cx,
            &notify,
            move |position, _, cx| {
                let Some(view) = drawn.upgrade() else {
                    return div().into_any_element();
                };
                let held = view.read(cx);
                let Some(pick) = held.detail.read(cx).featured().get(position) else {
                    return div().into_any_element();
                };
                let id = SharedString::from(format!("genre-featured-{position}"));
                cards::item_card(id, &pick.item, &held.playback, cx)
                    .eyebrow(pick.badge.clone())
                    .tile(tile)
                    .flat()
                    .aria_position_in_set(position + 1)
                    .aria_size_of_set(count)
                    .into_any_element()
            },
        ))
    }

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

        let featured = self.featured(window, cx);
        let detail = self.detail.read(cx);
        let loading = detail.is_loading();
        let title = detail.name().map(str::to_owned);
        let sections = detail.sections();
        let empty = !loading && sections.is_empty() && detail.featured().is_empty();
        let (mode, width) = (self.mode, self.width);
        // A provider whose New page is only a shelf or two shows what they hold in full.
        let whole = detail.id() == Some(music::NEW_FEED) && sections.len() <= SPARSE;
        let shelves = match category_directory(&sections) {
            Some(categories) => vec![shelves::categories(
                "genre-directory",
                &categories,
                width,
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
                                // A provider names its New page by a Fluent key, and any
                                // other genre by its own name, which stays as it is.
                                let name = i18n::translate(&title);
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
                            .children(featured)
                            .children(shelves),
                    ),
            )
            .into_any_element()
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
