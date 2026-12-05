use std::rc::Rc;
use std::sync::Arc;

use crate::chrome::Chrome;
use crate::shared::menus::{Item, ItemMenu};
use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, MouseDownEvent, Pixels, Point, Render, ScrollHandle,
    SpringConfig, Task, WeakEntity, Window, div, linear_color_stop, linear_gradient, px,
};
use i18n::t;
use music::GenreItem;
use state::{Home, Network, Playback, PlaybackState, Sonora};
use ui::{ActiveTheme as _, CoverPalette, Lazy, Mode, Popup, Scrollbar, Scroller, Sprung, palette};

use crate::shared::picks::{Picks, Shape};
use crate::shared::shelves::Shelves;
use crate::shared::tracks::{PlaybackStatus, playback_status};
use crate::shared::trouble;

const STEADY: Pixels = px(0.5);
/// Total height of the soft faded gradient backdrop at the top of the window.
pub(crate) const BACKDROP_HEIGHT: Pixels = px(840.);
/// Accent glow at the top of the window when cover art colours are sampled.
const HERO_ART_GLOW: f32 = 0.18;
/// Secondary tint at the top of the window when cover art colours are sampled.
const HERO_ART_BASE: f32 = 0.24;
/// Default accent glow when no song is playing or paused.
const HERO_FALLBACK_GLOW: f32 = 0.14;
/// Default secondary tint when no song is playing or paused.
const HERO_FALLBACK_BASE: f32 = 0.22;
/// Vertical point (0..1) where the backdrop finishes fading into the page ground.
const HERO_FADE_END: f32 = 0.96;
/// Spring for crossfading between Home backdrop gradients when the active track changes.
const HERO_FADE_SPRING: SpringConfig = ui::spring(0.55, 0.);
/// Threshold at which the backdrop crossfade spring counts as settled.
const HERO_FADE_REST: f32 = 1e-3;

pub(crate) struct HomeView {
    home: Entity<Home>,
    playback: Entity<Playback>,
    playback_status: PlaybackStatus,
    shelves: Entity<Shelves>,
    width: Pixels,
    quick_picks: Pager,
    scrollbar: Entity<Scrollbar>,
    /// The submenu state of a track's context menu.
    menus: ItemMenu,
    context_menu: Option<(Item, Point<Pixels>)>,
}

/// Crossfading window backdrop view, cached once settled so window moves do not re-paint.
pub(crate) struct Backdrop {
    playback: Entity<Playback>,
    cover: Option<Arc<str>>,
    palette: CoverPalette,
    prev_palette: Option<CoverPalette>,
    fade: Option<Sprung>,
    task: Option<Task<()>>,
}

impl Backdrop {
    /// Creates a backdrop view observing playback and theme changes.
    pub(crate) fn new(playback: Entity<Playback>, cx: &mut Context<Self>) -> Self {
        cx.observe(&playback, |this, _, cx| this.sync_cover(cx))
            .detach();
        cx.observe_global::<ui::Theme>(|_, cx| cx.notify()).detach();

        let mut backdrop = Self {
            playback,
            cover: None,
            palette: CoverPalette::default(),
            prev_palette: None,
            fade: None,
            task: None,
        };
        backdrop.sync_cover(cx);
        backdrop
    }

    /// Whether the backdrop is currently crossfading and should bypass the view cache.
    pub(crate) fn is_fading(&self) -> bool {
        self.fade.is_some()
    }

    fn sync_cover(&mut self, cx: &mut Context<Self>) {
        let next = active_cover(&self.playback, cx);
        if next == self.cover {
            return;
        }
        self.cover = next.clone();

        let Some(cover) = next else {
            self.task = None;
            self.start_fade(CoverPalette::default(), cx);
            return;
        };

        let sampled = palette(cover.clone(), cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let palette = sampled.await;
            this.update(cx, |this, cx| {
                if this.cover.as_ref() == Some(&cover) {
                    this.start_fade(palette, cx);
                }
            })
            .ok();
        }));
    }

    fn start_fade(&mut self, next: CoverPalette, cx: &mut Context<Self>) {
        if (next.primary, next.secondary) == (self.palette.primary, self.palette.secondary) {
            return;
        }
        if cx.reduce_motion() {
            self.prev_palette = None;
            self.fade = None;
        } else {
            self.prev_palette = Some(self.palette);
            self.fade = Some(Sprung::at(0.));
        }
        self.palette = next;
        cx.notify();
    }
}

impl Render for Backdrop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let progress = match &mut self.fade {
            Some(spring) => {
                let value = spring
                    .follow(1., HERO_FADE_SPRING, HERO_FADE_REST, window, cx)
                    .clamp(0., 1.);
                if spring.resting() {
                    self.prev_palette = None;
                    self.fade = None;
                    1.
                } else {
                    value
                }
            }
            None => 1.,
        };

        let theme = cx.theme();
        let fading = self.fade.is_some();

        div()
            .size_full()
            .overflow_hidden()
            .when(fading, |this| {
                this.when_some(self.prev_palette, |this, prev| {
                    this.child(backdrop_layer(prev, theme).opacity(1. - progress))
                })
            })
            .child(backdrop_layer(self.palette, theme).when(fading, |this| this.opacity(progress)))
    }
}

#[derive(Default)]
struct Pager {
    columns: usize,
    page: usize,
}

impl Pager {
    fn fit(&mut self, columns: usize, pages: usize) -> usize {
        if self.columns != columns {
            self.columns = columns;
            self.page = 0;
        }
        self.page = self.page.min(pages.saturating_sub(1));
        self.page
    }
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

        let shelves = cx.new(|_| Shelves::new("home-shelf", me, playback.clone()));
        cx.observe(&shelves, |_, _, cx| cx.notify()).detach();

        let current_playback = playback_status(&playback, cx);
        cx.observe(&playback, |this, playback, cx| {
            let current = playback_status(&playback, cx);
            if this.playback_status != current {
                this.playback_status = current;
                cx.notify();
            }
        })
        .detach();

        Self {
            home,
            playback,
            playback_status: current_playback,
            shelves,
            width: Pixels::ZERO,
            quick_picks: Pager::default(),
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
    fn quick_picks(&mut self, width: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let items = self.home.read(cx).quick_picks();
        let shape = Shape::new(width, items.len());
        let pages = shape.pages;
        let page = self.quick_picks.fit(shape.columns, shape.pages);
        let opened = items.clone();
        let home = cx.entity().downgrade();

        let home_state = self.home.read(cx);
        let loading = home_state.is_loading(cx) || home_state.is_feeding();

        Picks::mixed("quick-picks", items, self.playback.clone(), width, page)
            .title("home-quick-picks")
            .vacancy("home-quick-picks-empty")
            .faded()
            .loading(loading)
            .on_previous(cx.listener(|this, _, _, cx| {
                this.quick_picks.page = this.quick_picks.page.saturating_sub(1);
                this.context_menu = None;
                cx.notify();
            }))
            .on_next(cx.listener(move |this, _, _, cx| {
                this.quick_picks.page = (this.quick_picks.page + 1).min(pages.saturating_sub(1));
                this.context_menu = None;
                cx.notify();
            }))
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

        let theme = *cx.theme();
        // The side padding sits on whole pixels, so Quick picks and the shelves under it are
        // laid out from one width and end on the same pixel at either side.
        let margin = Chrome::margin(window, cx);
        let pad = window.pixel_snap(theme.metrics.inset + margin);
        let shift = Chrome::shift(margin, window, cx);
        let available = (Chrome::content(window, cx) - pad * 2.).max(ui::MIN_CONTENT);
        if (available - self.width).abs() >= STEADY {
            self.width = available;
        }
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
        let width = self.width;
        let shelves = self.shelves.update(cx, |shelves, cx| {
            let mut list = Vec::new();
            if !sections.is_empty() {
                list.push(shelves.render(sections, Mode::Grid, width, window, cx));
            }
            if feeding {
                list.extend(shelves.pending(width, window, cx));
            }
            list
        });

        Scroller::new("home-page", &self.scrollbar)
            .hold()
            .bottom_inset(crate::chrome::Chrome::track_bottom(cx))
            .top_inset(crate::chrome::Chrome::sheet_corners(cx).top_right)
            .py(theme.metrics.inset)
            .pl(pad + shift)
            .pr(pad - shift)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_8()
                    .child(ui::held("home-quick-picks", picks))
                    .children(shelves),
            )
            .when_some(context_menu, |this, menu| this.child(menu))
            .into_any_element()
    }
}

/// Returns the cover URL of the currently playing or paused track, if any.
fn active_cover(playback: &Entity<Playback>, cx: &App) -> Option<Arc<str>> {
    let playback = playback.read(cx);
    if !matches!(
        playback.state(),
        PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Loading
    ) {
        return None;
    }
    playback.track()?.cover.clone()
}

/// Renders one gradient layer for the Home backdrop so two layers can crossfade cleanly.
fn backdrop_layer(palette: CoverPalette, theme: &ui::Theme) -> gpui::Div {
    let wash_top = match (palette.primary, palette.secondary) {
        (Some(primary), secondary) => secondary
            .unwrap_or(primary)
            .opacity(HERO_ART_BASE)
            .blend(primary.opacity(HERO_ART_GLOW)),
        (None, _) => theme
            .secondary
            .opacity(HERO_FALLBACK_BASE)
            .blend(theme.primary.opacity(HERO_FALLBACK_GLOW)),
    };

    div().absolute().inset_0().bg(linear_gradient(
        180.,
        linear_color_stop(wash_top, 0.),
        linear_color_stop(wash_top.opacity(0.), HERO_FADE_END),
    ))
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
