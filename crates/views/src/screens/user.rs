use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Render, ScrollHandle, SharedString, Window, div};
use i18n::t;
use music::GenreItem;
use state::{Playback, Profile, Shelf};
use ui::{ActiveTheme as _, Card, Label, Scrollbar, Steady};

use crate::chrome::Chrome;
use crate::shared::album_grid::CardGrid;
use crate::shared::cards;
use crate::shared::format;
use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::page::Page;
use crate::shared::trouble;

const FALLBACK: &str = "icons/user.svg";
const PENDING: usize = 6;

pub(crate) struct UserView {
    profile: Entity<Profile>,
    playback: Entity<Playback>,
    scrollbar: Entity<Scrollbar>,
    width: Steady,
}

impl UserView {
    pub(crate) fn new(
        profile: Entity<Profile>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = cx.entity_id();

        cx.observe(&profile, |this, _, cx| {
            this.scrollbar
                .read(cx)
                .scroll()
                .set_offset(gpui::Point::default());
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();

        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        Self {
            profile,
            playback,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            width: Steady::default(),
        }
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let profile = self.profile.read(cx);
        let user = profile.user();
        let title = user
            .map(|user| SharedString::from(user.who.name.clone()))
            .or_else(|| profile.id().map(|id| SharedString::from(id.to_owned())))
            .unwrap_or_default();

        let mut strip = HeroMetaStrip::new();
        if let Some(followers) = user.and_then(|user| user.followers) {
            let value = format::count(followers);
            strip = strip.text(t!("user-followers", count = followers, value = &value));
        }
        if let Some(following) = user.and_then(|user| user.following) {
            let value = format::count(following);
            strip = strip.text(t!("user-following", count = following, value = &value));
        }

        PageHero::new("user-hero", title)
            .pending(user.is_none() && profile.is_loading())
            .cover(user.and_then(|user| user.who.avatar.clone()))
            .circle()
            .fallback(FALLBACK)
            .eyebrow(t!("user-eyebrow"))
            .meta(strip)
    }

    fn playlists(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let profile = self.profile.read(cx);
        let loading = profile.is_loading();
        let listed: Vec<_> = profile
            .user()
            .iter()
            .flat_map(|user| &user.shelves)
            .flat_map(|shelf| &shelf.items)
            .filter_map(|item| match item {
                GenreItem::Playlist(playlist) => Some(playlist),
                _ => None,
            })
            .collect();
        let layout = CardGrid::layout(self.width.get(), window, cx);

        let total = listed.len();
        let cards = match loading {
            true => (0..PENDING)
                .map(|place| {
                    Card::skeleton(("user-pending", place))
                        .tile(layout.card)
                        .into_any_element()
                })
                .collect(),
            false => listed
                .iter()
                .enumerate()
                .map(|(place, playlist)| {
                    let id = SharedString::from(format!("user-playlist-{}", playlist.id));
                    let card = cards::playlist_card(id, playlist, &self.playback, cx)
                        .tile(layout.card)
                        .flat()
                        .aria_position_in_set(place + 1)
                        .aria_size_of_set(total);
                    ui::held(("user-playlist-card", place), card).into_any_element()
                })
                .collect::<Vec<_>>(),
        };
        let empty = cards.is_empty();

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child({
                let label = t!("user-playlists");
                Label::new(label)
                    .title()
                    .heading("user-playlists-heading", 2)
            })
            .when(empty, |this| {
                this.child(
                    Label::new(t!("user-playlists-empty"))
                        .vacant()
                        .status("user-playlists-empty"),
                )
            })
            .when(!empty, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .w_full()
                        .gap_x(layout.gap)
                        .gap_y_6()
                        .children(cards),
                )
            })
    }
}

impl UserView {
    /// The page a profile that did not load shows instead of its header and playlists. Opening
    /// the same profile again is the retry, since a failed load leaves the page empty.
    fn failure(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let id = self.profile.read(cx).id()?.to_owned();
        let reason = match trouble::unreachable(Shelf::Streaming, cx) {
            true => None,
            false => Some(self.profile.read(cx).error()?.to_owned()),
        };
        let profile = self.profile.clone();

        Some(
            trouble::lost(
                "user-lost",
                t!("trouble-not-loaded"),
                reason.as_deref(),
                move |_, _, cx| {
                    let id = id.clone();
                    profile.update(cx, |profile, cx| profile.open(&id, cx));
                },
                cx,
            )
            .size_full()
            .into_any_element(),
        )
    }
}

impl Render for UserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(failure) = self.failure(cx) {
            return div()
                .id("user-failure")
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

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                Page::new("user-page", &self.scrollbar)
                    .hold()
                    .side(pad)
                    .py(pad)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_8()
                            .child(self.header(cx))
                            .child(self.playlists(window, cx)),
                    ),
            )
            .into_any_element()
    }
}
