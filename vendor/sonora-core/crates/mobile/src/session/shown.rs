//! Which account the pages show, and what counts as a switch to another one.

use super::{Accounts, held};
use crate::Sonora;
use crate::player::Command;

/// Whose sign-in an account slot holds: the service's own id of the listener and the address of the
/// server. Either is missing where nobody knows it.
struct Holder {
    profile: Option<String>,
    location: Option<String>,
}

impl Holder {
    /// Whether `other` is known to be another listener or another server.
    fn differs(&self, other: &Self) -> bool {
        let differ = |one: &Option<String>, two: &Option<String>| {
            one.is_some() && two.is_some() && one != two
        };
        differ(&self.profile, &other.profile) || differ(&self.location, &other.location)
    }
}

/// What was shown before a sign-in, for [`Accounts::arrive`].
pub(crate) struct Before {
    chosen: Option<String>,
    shown: Option<String>,
    holder: Option<Holder>,
}

impl Accounts {
    /// The account the pages show: the chosen one, or the first of the others while that one is
    /// gone. Nothing until an account was chosen.
    pub(crate) fn shown(&self) -> Option<String> {
        let chosen = held(&self.chosen).clone()?;
        if self.has(&chosen) {
            return Some(chosen);
        }
        Some(
            self.accounts()
                .into_iter()
                .next()
                .map_or(chosen, |account| account.slug),
        )
    }

    /// Notes that the pages show `slug` and says whether they left another account for it. The
    /// first choice of a launch leaves none.
    pub(crate) fn show(&self, slug: Option<String>) -> bool {
        let before = self.shown();
        let left = before.is_some() && slug.is_some() && before != slug;
        *held(&self.chosen) = slug;
        left
    }

    /// Notes that `slug` signs out and says whether the pages showed it.
    pub(crate) fn part(&self, slug: &str) -> bool {
        let shown = self.shown().as_deref() == Some(slug);
        held(&self.chosen).take_if(|chosen| chosen == slug);
        shown
    }

    fn holder(&self, slug: &str) -> Option<Holder> {
        let provider = self.provider(slug).ok()?;
        let signed = held(&self.signed)
            .get(slug)
            .map(|signed| signed.account.profile.clone());
        let profile = signed.unwrap_or_else(|| self.known_account(provider.as_ref()).profile);
        Some(Holder {
            profile,
            location: provider.location(),
        })
    }

    /// Has to be called before the sign-in or the change of `slug` that [`Self::arrive`] takes in.
    pub(crate) fn before(&self, slug: &str) -> Before {
        let chosen = held(&self.chosen).clone();
        Before {
            chosen,
            shown: self.shown(),
            holder: self.holder(slug),
        }
    }

    /// Takes in that `slug` signed in, which the pages show from now on, and says whether they left
    /// another account for it. The same slot in the hands of another listener is another account.
    /// The chosen account that signed in again is not.
    pub(crate) fn arrive(&self, slug: &str, before: Before) -> bool {
        *held(&self.chosen) = Some(slug.to_owned());
        let Before {
            chosen,
            shown,
            holder,
        } = before;
        if chosen.as_deref() == Some(slug) || shown.as_deref() == Some(slug) {
            return holder
                .zip(self.holder(slug))
                .is_some_and(|(old, new)| old.differs(&new));
        }
        shown.is_some()
    }
}

#[uniffi::export]
impl Sonora {
    /// Says which account the pages show, or that there is none. Going from one account to another
    /// stops the music and empties the queue. Naming the account that is shown already changes
    /// nothing, and neither does the first call after the start.
    pub fn show_account(&self, slug: Option<String>) {
        if self.accounts.show(slug) {
            self.player.send(Command::Leave);
        }
    }
}

impl Sonora {
    /// Lets go of what plays when `slug` came in and takes another account's place.
    pub(crate) fn welcome(&self, slug: &str, before: Before) {
        if self.accounts.arrive(slug, before) {
            self.player.send(Command::Leave);
        }
    }

    /// Lets go of what plays when the account that signs out is the one on show.
    pub(crate) fn see_off(&self, slug: &str) {
        if self.accounts.part(slug) {
            self.player.send(Command::Leave);
        }
    }
}
