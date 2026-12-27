//! The page of an account on the streaming provider: its header, what it says about itself and
//! the shelves it shows to everyone. `state::Profile` reads it, and this only draws it.

mod header;
mod people;
mod shelves;
mod side;

use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, Render, ScrollHandle, SharedString, Window, div};
use i18n::t;
use music::GenreSection;
use router::trail;
use state::{Playback, Profile, Shelf};
use ui::{ActiveTheme as _, Mode, Scrollbar, Steady, Vacancy};

pub(crate) use self::people::PeopleView;

use crate::chrome::Chrome;
use crate::shared::account::{PERSON, own_account};
use crate::shared::description::Description;
use crate::shared::page::Page;
use crate::shared::places::Places;
use crate::shared::shelves::{SPARSE, Shelves};
use crate::shared::trouble;

/// How many lines of what an account wrote about itself show until all of it is asked for.
const ABOUT_LINES: usize = 3;
/// How wide that text runs, in covers, so its lines stay readable on a wide page.
const ABOUT_WIDTH: f32 = 5.;

pub(crate) struct UserView {
    profile: Entity<Profile>,
    shelves: Entity<Shelves>,
    /// The profile's shelves as the page draws them, built again only when the profile changes.
    sections: Rc<Vec<GenreSection>>,
    /// The account on show, so only another one moves the page.
    shown: Option<String>,
    places: Places<String>,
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

        cx.observe(&profile, |this, _, cx| this.follow(cx)).detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        let shelves = cx.new(|_| Shelves::new("user-shelf", playback));
        cx.observe(&shelves, |_, _, cx| cx.notify()).detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        let scroll = ScrollHandle::new();

        Self {
            profile,
            shelves,
            sections: Rc::default(),
            shown: None,
            places: Places::new(scroll.clone()),
            scrollbar: cx.new(|_| Scrollbar::new(scroll).watching(id)),
            width: Steady::default(),
        }
    }

    /// Takes in what the profile holds now. Another account starts the page and its shelves over,
    /// unless Back or Forward led to one that is still kept, whose page stands where it was left.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let profile = self.profile.read(cx);
        if self.shown.as_deref() != profile.id() {
            let resumed = profile.user().is_some() && trail(cx).read(cx).returned();
            let left = std::mem::replace(&mut self.shown, profile.id().map(str::to_owned));
            self.places.turn(left, self.shown.as_ref(), resumed);
            self.shelves.update(cx, |shelves, _| shelves.reset());
        }
        let user = self.profile.read(cx).user();
        self.sections = Rc::new(user.map(shelves::sections).unwrap_or_default());
        cx.notify();
    }

    /// What the account wrote about itself.
    fn about(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let profile = self.profile.read(cx);
        let key = SharedString::from(format!("user-about-{}", profile.id()?));
        let about = Description::new(key, t!("user-about"), profile.user()?.about.as_deref()?)?;
        Some(
            div()
                .max_w(cx.theme().metrics.cover * ABOUT_WIDTH)
                .child(about.lines(ABOUT_LINES))
                .into_any_element(),
        )
    }

    /// The account's shelves, their skeletons while it loads, or a word that it shows none.
    fn shelves(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let profile = self.profile.read(cx);
        let (loading, ready) = (profile.is_loading(), profile.user().is_some());
        if ready && self.sections.is_empty() {
            let detail = match profile.id().is_some_and(|id| own_account(id, cx)) {
                true => t!("user-empty-own"),
                false => t!("user-empty-detail"),
            };
            return vec![
                Vacancy::new(t!("user-empty"))
                    .detail(detail)
                    .icon(PERSON)
                    .spoken("user-empty")
                    .into_any_element(),
            ];
        }
        let (sections, width) = (self.sections.clone(), self.width.get());
        self.shelves.update(cx, |shelves, cx| match loading {
            true => shelves.pending(width, window, cx),
            false => {
                shelves.whole(sections.len() <= SPARSE);
                vec![shelves.render(sections, Mode::Grid, width, window, cx)]
            }
        })
    }

    /// The page a profile that did not load shows instead of its header and shelves. Opening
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

        let pad = cx.theme().metrics.inset;
        let room = Page::content_width(window, pad * 2., cx);
        self.width.follow(room);
        let about = self.about(cx);
        let shelves = self.shelves(window, cx);
        let stage = header::stage(&self.profile, &self.scrollbar, cx);
        let hero = header::hero(&self.profile, self.width.get(), window, cx);

        Page::new("user-page", &self.scrollbar)
            .hold()
            .py(pad)
            .sticky_header(stage, hero, window, cx)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_8()
                    .px(pad)
                    .children(about)
                    .children(shelves),
            )
            .into_any_element()
    }
}
