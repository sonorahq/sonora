//! How the app words either side of who follows whom, and the page that lists it.

use gpui::SharedString;
use i18n::{FluentArgs, Value as _};
use music::Circle;
use router::Destination;

use crate::shared::format;

/// One side of who follows whom around an account.
pub(super) struct Side {
    pub(super) circle: Circle,
    /// The Fluent key of what the side is called, which also names its elements.
    pub(super) name: &'static str,
    /// The Fluent key of how many accounts are on it.
    count: &'static str,
    /// The Fluent key of what its list says with nobody on it.
    vacancy: &'static str,
    page: fn(SharedString) -> Destination,
}

/// Both sides, in the order the app shows them.
pub(super) static SIDES: [Side; 2] = [
    Side {
        circle: Circle::Followers,
        name: "people-followers",
        count: "user-followers",
        vacancy: "people-followers-empty",
        page: Destination::Followers,
    },
    Side {
        circle: Circle::Following,
        name: "people-following",
        count: "user-following",
        vacancy: "people-following-empty",
        page: Destination::Following,
    },
];

impl Side {
    pub(super) fn of(circle: Circle) -> &'static Self {
        let [followers, following] = &SIDES;
        match circle {
            Circle::Followers => followers,
            Circle::Following => following,
        }
    }

    pub(super) fn label(&self) -> SharedString {
        i18n::lookup(self.name, None)
    }

    /// `count` accounts on this side, as the header words them.
    pub(super) fn counted(&self, count: u64) -> SharedString {
        let shown = format::count(count);
        let mut args = FluentArgs::new();
        args.set("count", count.value());
        args.set("value", (&shown).value());
        i18n::lookup(self.count, Some(&args))
    }

    pub(super) fn vacancy(&self) -> SharedString {
        i18n::lookup(self.vacancy, None)
    }

    /// The page that lists this side of the account `id`.
    pub(super) fn page(&self, id: &str) -> Destination {
        (self.page)(SharedString::from(id.to_owned()))
    }
}
