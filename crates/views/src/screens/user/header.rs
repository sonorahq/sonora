//! The top of an account's page: its picture over its banner, its names and counts, and what the
//! listener can do with it.

use gpui::prelude::*;
use gpui::{App, Entity, Pixels, SharedString, Window, div, transparent_black};
use i18n::t;
use music::features::BannerShape;
use music::{Circle, ItemId, UserDetail};
use router::{Destination, Link as _, navigate};
use state::{Profile, Shelf, Sonora};
use ui::{ActiveTheme as _, Button, Label, PinKind, Scrollbar};

use super::PERSON;
use super::side::Side;
use crate::shared::copy_text;
use crate::shared::hero::{ACTION_GAP, HeroMetaStrip, PageHero};
use crate::shared::stage::Stage;

/// The hero of the account `profile` has open on a page `width` wide, a skeleton while it loads.
/// Where its buttons do not all fit, the one to the artist page keeps only its icon.
pub(super) fn hero(
    profile: &Entity<Profile>,
    width: Pixels,
    window: &Window,
    cx: &App,
) -> PageHero {
    let held = profile.read(cx);
    let user = held.user();
    let title = user
        .map(|user| user.who.name.clone())
        .or_else(|| held.id().map(str::to_owned))
        .unwrap_or_default();
    let follow = held
        .followed(cx)
        .map(|followed| follow_button(profile.clone(), followed));
    let copy = user.and_then(|user| user.url.clone()).map(copy_button);
    let room = PageHero::room(width, window, cx);
    let artist = user.and_then(|user| user.artist.clone()).map(|artist| {
        let beside = [follow.as_ref(), copy.as_ref()];
        artist_button(artist, beside.into_iter().flatten(), room, window)
    });

    PageHero::new("user-hero", title)
        .pending(user.is_none() && held.is_loading())
        .cover(user.and_then(|user| user.who.avatar.clone()))
        .circle()
        .fallback(PERSON)
        .when(
            Sonora::global(cx).settings.read(cx).backdrops(),
            PageHero::shadowed,
        )
        .eyebrow(t!("user-eyebrow"))
        .when_some(user, |hero, user| hero.meta(facts(user, held, cx)))
        .actions(follow)
        .actions(artist)
        .actions(copy)
}

/// What stands behind the hero: the account's own banner, a wash of its picture without one, or
/// the theme's accent for an account with neither.
pub(super) fn stage(profile: &Entity<Profile>, bar: &Entity<Scrollbar>, cx: &App) -> Stage {
    let stage = Stage::backdrop(bar);
    let held = profile.read(cx);
    let Some(user) = held.user() else {
        // the banner's room stands ready while nobody knows which of them it is
        return stage.cover(None, None);
    };
    match (&user.banner, &user.who.avatar) {
        (Some(banner), _) => {
            let session = Sonora::global(cx).session.read(cx);
            let shape = session.features_of(Shelf::Streaming).get::<BannerShape>();
            stage.picture(banner.clone(), shape.as_deref().copied())
        }
        (None, Some(avatar)) => stage.cover(Some(avatar.clone()), None),
        (None, None) => stage.accent(),
    }
}

/// The line under the name: the handle, then how many accounts stand on either side.
fn facts(user: &UserDetail, profile: &Profile, cx: &App) -> HeroMetaStrip {
    let listed = profile.has_circles(cx);
    let strip = match &user.handle {
        Some(handle) => HeroMetaStrip::new().text(t!("user-handle", handle = handle)),
        None => HeroMetaStrip::new(),
    };
    [
        (Circle::Followers, user.followers),
        (Circle::Following, user.following),
    ]
    .into_iter()
    .filter_map(|(circle, count)| Some((Side::of(circle), count?)))
    .fold(strip, |strip, (side, count)| {
        strip.item(Count {
            side,
            count,
            // a list of nobody is no page worth opening
            to: (listed && count > 0).then(|| side.page(&user.who.id)),
        })
    })
}

/// How many accounts stand on one side of the account, as a link to the list of them where
/// there is one.
#[derive(IntoElement)]
struct Count {
    side: &'static Side,
    count: u64,
    to: Option<Destination>,
}

impl RenderOnce for Count {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = self.side.counted(self.count);
        let lit = cx.theme().foreground;
        match self.to {
            Some(to) => div()
                .id(self.side.name)
                .aria_label(text.clone())
                .hover(move |style| style.text_color(lit).underline())
                .link(to)
                .child(text)
                .into_any_element(),
            None => Label::new(text).spoken(self.side.name).into_any_element(),
        }
    }
}

/// Follows the account or stops following it. The button keeps one width whichever it says.
fn follow_button(profile: Entity<Profile>, followed: bool) -> Button {
    let (follow, following) = (t!("user-follow"), t!("user-followed"));
    let reserve = [follow.clone(), following.clone()];
    let button = Button::new("user-follow").reserve(reserve);
    match followed {
        true => button.label(following).icon("icons/check.svg").outline(),
        // the outline of the other look takes room as well, so this one leaves as much
        false => button
            .label(follow)
            .icon("icons/plus.svg")
            .primary()
            .border_1()
            .border_color(transparent_black()),
    }
    .toggled(followed)
    .on_click(move |_, _, cx| profile.update(cx, |profile, cx| profile.toggle_follow(cx)))
}

/// Opens the artist page of an account that also puts out music. It says so where it fits into
/// `room` with the buttons `beside` it, and on hover otherwise.
fn artist_button<'a>(
    artist: ItemId,
    beside: impl Iterator<Item = &'a Button>,
    room: Pixels,
    window: &Window,
) -> Button {
    let page = Destination::Artist(SharedString::from(artist.text()));
    let button = Button::new("user-artist")
        .icon(PinKind::Artist.icon())
        .outline()
        .on_click(move |_, _, cx| navigate(page.clone(), cx));
    let gap = ACTION_GAP.to_pixels(window.rem_size());
    let taken = beside.fold(Pixels::ZERO, |taken, button| {
        taken + button.measure(window) + gap
    });
    let label = t!("user-artist");
    match taken + Button::width([label.clone()], window) <= room {
        true => button.label(label),
        false => button.tooltip("user-artist"),
    }
}

fn copy_button(url: String) -> Button {
    Button::new("user-copy-link")
        .icon("icons/link.svg")
        .tooltip("menu-copy-link")
        .outline()
        .on_click(move |_, _, cx| copy_text(url.clone(), "toast-link-copied", cx))
}
