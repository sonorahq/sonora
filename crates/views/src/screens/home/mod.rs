use std::rc::Rc;

use crate::chrome::Chrome;
use crate::shared::menus::{Item, ItemMenu};
use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, MouseDownEvent, Pixels, Point, Render, ScrollHandle,
    SharedString, WeakEntity, Window, div,
};
use i18n::t;
use music::GenreItem;
use router::{Destination, navigate};
use state::{Home, Network, Playback, PlaybackStatus, Sonora, StatsRange, listening_stats};
use ui::{ActiveTheme as _, Button, Label, Lazy, Mode, Popup, Scrollbar, Steady, runtime};

use crate::shared::page::Page;
use crate::shared::picks::Picks;
use crate::shared::shelves::Shelves;
use crate::shared::trouble;

pub(crate) struct HomeView {
    home: Entity<Home>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    shelves: Entity<Shelves>,
    width: Steady,
    scrollbar: Entity<Scrollbar>,
    /// The submenu state of a track's context menu.
    menus: ItemMenu,
    context_menu: Option<(Item, Point<Pixels>)>,
}

impl HomeView {
    pub(crate) fn new(
        home: Entity<Home>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = cx.entity_id();
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));
        let menus = ItemMenu::new(playlist_scrollbar, cx);

        cx.observe(&home, |this, _, cx| {
            this.menus.reset(cx);
            this.context_menu = None;
            cx.notify();
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let history = Sonora::global(cx).history.clone();
        cx.observe(&history, |_, _, cx| cx.notify()).detach();

        let shelves = cx.new(|_| Shelves::new("home-shelf", playback.clone()));
        cx.observe(&shelves, |_, _, cx| cx.notify()).detach();

        let current_playback = PlaybackStatus::of(playback.read(cx), cx);
        cx.observe(&playback, |this, playback, cx| {
            if this.playback_status.follow(playback.read(cx), cx) {
                cx.notify();
            }
        })
        .detach();

        Self {
            home,
            playback,
            playback_status: current_playback,
            shelves,
            width: Steady::default(),
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(me)),
            menus,
            context_menu: None,
        }
    }

    /// Tells the feed whether this page is the one on screen, so it lands changes to what is
    /// drawn only while nobody is looking.
    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.home
            .update(cx, |home, cx| home.set_visible(visible, cx));
    }

    /// Fetches the feed and the library it mixes from again.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.home.update(cx, |home, cx| home.refresh(cx));
    }

    /// Whether Quick picks or the shelves are still on their way.
    pub(crate) fn is_loading(&self, cx: &App) -> bool {
        let home = self.home.read(cx);
        home.is_loading(cx) || home.is_feeding()
    }

    /// The Quick picks deck, the one deck on the page: what the provider lists as played lately
    /// and its picks after them, a skeleton while they are on their way.
    fn quick_picks(&self, width: Pixels, cx: &Context<Self>) -> AnyElement {
        let items = self.home.read(cx).quick_picks();
        let opened = items.clone();
        let home = cx.entity().downgrade();

        Picks::mixed("quick-picks", items, self.playback.clone(), width)
            .title("home-quick-picks")
            .vacancy("home-quick-picks-empty")
            .loading(self.home.read(cx).is_loading(cx))
            .on_context_menu(move |place, event, _, cx| {
                open_item_menu(&home, &opened, place, event, cx);
            })
            .into_any_element()
    }

    /// The page home shows in place of its shelves: the No connection state the moment the
    /// network is gone, since every row here comes from the provider, and the reason its feed
    /// failed otherwise. Asking for the feed again is the retry, and it starts the pauses
    /// between tries over.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.home.read(cx).is_local(cx) {
            return None;
        }
        let reason = match Network::lost(cx) {
            true => None,
            false => Some(self.home.read(cx).error()?.to_owned()),
        };
        let home = self.home.clone();

        Some(
            trouble::lost(
                "home-lost",
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| {
                    home.update(cx, |home, cx| home.retry(cx));
                },
                cx,
            )
            .size_full()
            .into_any_element(),
        )
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = Sonora::global(cx).session.read(cx);
        if session.local_only() && session.local_paths().is_empty() && !session.scanning() {
            return div()
                .size_full()
                .child(crate::shared::local::unconfigured("home-local-folder", cx))
                .into_any_element();
        }
        if let Some(failure) = self.failure(cx) {
            return div()
                .id("home-failure")
                .role(Role::Alert)
                .size_full()
                .child(failure)
                .into_any_element();
        }

        let inset = cx.theme().metrics.inset;
        // The side padding sits on whole pixels, so Quick picks and the shelves under it are
        // laid out from one width and end on the same pixel at either side.
        let sides = Chrome::snapped_sides(inset, window, cx);
        let available =
            (Chrome::content(window, cx) - (sides.left + sides.right)).max(ui::MIN_CONTENT);
        self.width.follow(available);
        let context_menu = self.context_menu.clone().map(|(item, position)| {
            let menu = item.menu(&self.menus, self.playback.clone(), false, cx);
            Popup::new(position, menu).on_close(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }))
        });

        let view = cx.entity();
        let picks = Lazy::new("home-quick-picks", move |_, cx| {
            view.update(cx, |this, cx| this.quick_picks(available, cx))
        });
        let sections = self.home.read(cx).sections();
        let feeding = self.home.read(cx).is_feeding();
        let width = self.width.get();
        let shelves = self
            .shelves
            .update(cx, |shelves, cx| match sections.is_empty() && feeding {
                true => shelves.pending(width, window, cx),
                false => vec![shelves.render(sections, Mode::Grid, width, window, cx)],
            });

        Page::new("home-page", &self.scrollbar)
            .hold()
            .snapped()
            .side(inset)
            .py(inset)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_8()
                    .child(home_stats(cx))
                    .child(ui::held("home-quick-picks", picks))
                    .children(shelves),
            )
            .when_some(context_menu, |this, menu| this.child(menu))
            .into_any_element()
    }
}

fn home_stats(cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    let stats = listening_stats(
        Sonora::global(cx).history.read(cx).tracks(),
        StatsRange::Week,
        jiff::Timestamp::now(),
        &jiff::tz::TimeZone::system(),
    );
    let detail = match stats.plays {
        0 => t!("home-stats-empty"),
        _ => SharedString::from(format!(
            "{} · {}",
            t!("stats-plays", count = stats.plays as i64),
            runtime(stats.listened)
        )),
    };
    let top = stats
        .top_artists
        .first()
        .map(|artist| SharedString::from(artist.name.clone()));

    div()
        .id("home-stats")
        .role(Role::Group)
        .aria_label(t!("stats-home-title"))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .p_3()
        .rounded(theme.radius)
        .bg(theme.secondary)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(Label::new(t!("stats-home-title")).eyebrow())
                .child(Label::new(detail))
                .when_some(top, |this, artist| {
                    this.child(
                        Label::new(artist)
                            .text_color(theme.muted_foreground)
                            .text_size(theme.text(ui::Text::Small)),
                    )
                }),
        )
        .child(
            Button::new("home-open-stats")
                .secondary()
                .label(t!("stats-home-open"))
                .on_click(|_, _, cx| navigate(Destination::Stats, cx)),
        )
}

fn open_item_menu(
    home: &WeakEntity<HomeView>,
    items: &Rc<Vec<GenreItem>>,
    place: usize,
    event: &MouseDownEvent,
    cx: &mut gpui::App,
) {
    let Some(item) = items.get(place).and_then(Item::of) else {
        return;
    };
    let Some(home) = home.upgrade() else {
        return;
    };
    home.update(cx, |this, cx| {
        this.menus.reset(cx);
        this.context_menu = Some((item, event.position));
        cx.notify();
    });
}
