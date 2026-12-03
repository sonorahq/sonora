use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Entity, Pixels, Render, ScrollHandle, SharedString, Window, div, px,
};
use i18n::t;
use state::{Origin, Playback, Profile};
use ui::{ActiveTheme as _, Card, Scrollbar, Scroller, heading, vacant};

use crate::chrome::Chrome;
use crate::shared::album_grid::CardGrid;
use crate::shared::cards;
use crate::shared::cells::{self, Showing};
use crate::shared::hero::{HeroMetaStrip, PageHero};
use crate::shared::trouble;

const FALLBACK: &str = "icons/user.svg";
const PENDING: usize = 6;
const STEADY: Pixels = px(0.5);

pub(crate) struct UserView {
    profile: Entity<Profile>,
    playback: Entity<Playback>,
    /// The playlists the cards play, listed again when the profile changes.
    origins: Vec<Origin>,
    /// What the cards last drew of playback.
    showing: Showing,
    scrollbar: Entity<Scrollbar>,
    width: Pixels,
}

impl UserView {
    pub(crate) fn new(
        profile: Entity<Profile>,
        playback: Entity<Playback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = cx.entity_id();

        cx.observe(&profile, |this, profile, cx| {
            this.scrollbar
                .read(cx)
                .scroll()
                .set_offset(gpui::Point::default());
            this.origins = origins(profile.read(cx));
            this.showing = Showing::of(&this.playback, &this.origins, cx);
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |this, playback, cx| {
            let current = Showing::of(&playback, &this.origins, cx);
            if this.showing != current {
                this.showing = current;
                cx.notify();
            }
        })
        .detach();

        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let origins = origins(profile.read(cx));
        Self {
            showing: Showing::of(&playback, &origins, cx),
            origins,
            profile,
            playback,
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(id)),
            width: Pixels::ZERO,
        }
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let profile = self.profile.read(cx);
        let user = profile.user();
        let title = user
            .map(|user| SharedString::from(user.name.clone()))
            .or_else(|| profile.id().map(|id| SharedString::from(id.to_owned())))
            .unwrap_or_default();

        let mut strip = HeroMetaStrip::new();
        if let Some(followers) = user.and_then(|user| user.followers) {
            let value = cells::count(followers);
            strip = strip.text(t!("user-followers", count = followers, value = &value));
        }
        if let Some(following) = user.and_then(|user| user.following) {
            let value = cells::count(following);
            strip = strip.text(t!("user-following", count = following, value = &value));
        }

        PageHero::new("user-hero", title)
            .pending(user.is_none() && profile.is_loading())
            .cover(user.and_then(|user| user.avatar.clone()))
            .circle()
            .fallback(FALLBACK)
            .eyebrow(t!("user-eyebrow"))
            .meta(strip)
    }

    fn playlists(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let profile = self.profile.read(cx);
        let loading = profile.is_loading();
        let listed = profile.playlists();
        let layout = CardGrid::layout(self.width, window);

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
                heading(label.clone(), cx)
                    .id("user-playlists-heading")
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(label)
            })
            .when(empty, |this| {
                let label = t!("user-playlists-empty");
                this.child(
                    div()
                        .id("user-playlists-empty")
                        .role(Role::Status)
                        .aria_label(label.clone())
                        .child(vacant(label, cx)),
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
        let reason = match trouble::unreachable(&id, cx) {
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
        let room = cells::content_width(window, pad * 2., cx);
        if (room - self.width).abs() >= STEADY {
            self.width = room;
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                Scroller::new("user-page", &self.scrollbar)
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
                            .child(self.header(cx))
                            .child(self.playlists(window, cx)),
                    ),
            )
            .into_any_element()
    }
}

/// The playlists of `profile` as the collections their cards play.
fn origins(profile: &Profile) -> Vec<Origin> {
    profile
        .playlists()
        .iter()
        .map(|playlist| Origin::playlist(playlist.id.clone()))
        .collect()
}
