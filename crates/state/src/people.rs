//! The accounts on one side of who follows whom around an account, read a page at a time as the
//! listener nears the end of those already up. The lists opened last are kept, so going back to
//! one shows everyone read so far at once.

use std::collections::HashSet;
use std::time::Instant;

use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use logic::profile::next;
use music::features::{Circles, Profiles};
use music::{Circle, Contributor, Follower, Pages};

use crate::recent::FRESH;
use crate::{Followed, Io, Library, LibraryEvent, Profile, Recent, Session, SessionEvent};

/// How many lists are kept.
const KEPT: usize = 16;

/// Which account a list is around, and which side of it the people are on.
type Around = (String, Circle);

/// The people a read brought in, and the rest of the listing while more may follow.
type Lot = (Vec<Follower>, Option<Pages<Follower>>);

/// One list, as far as it is read. Its reads go on while another list is on show.
#[derive(Default)]
struct List {
    people: Vec<Follower>,
    /// The ids in `people`, since a listing that shifts between two pages repeats someone.
    ids: HashSet<String>,
    /// How many of `people` the first page brought, which tells whether a later look finds the
    /// same.
    head: usize,
    /// The rest of the listing. It is taken while a page is read.
    pages: Option<Pages<Follower>>,
    /// When the start of the list was read, or `None` before that and once it has gone out of date.
    read: Option<Instant>,
    /// Whether the list changed while its start was being read, so that read may be out of date.
    outdated: bool,
    error: Option<String>,
    /// Reads the start of the list, for the first time or again.
    start: Option<Task<()>>,
    /// Reads the page after those in `people`.
    more: Option<Task<()>>,
}

impl List {
    fn fresh(&self) -> bool {
        self.read.is_some_and(|read| read.elapsed() < FRESH)
    }

    /// Has the list read from its start again the next time it opens. The people in it show until
    /// then, and none of them are kept after it, since anyone may have left.
    fn outdate(&mut self) {
        (self.read, self.head) = (None, 0);
        self.outdated = self.start.is_some();
    }

    /// Takes in the start of the list. One that starts as before keeps everyone read since, and
    /// any other starts over.
    fn begin(&mut self, lot: Lot) {
        self.renew(lot);
        if std::mem::take(&mut self.outdated) {
            self.outdate();
        }
    }

    fn renew(&mut self, (people, pages): Lot) {
        self.read = Some(Instant::now());
        self.error = None;
        let same = self.head == people.len()
            && self
                .people
                .iter()
                .zip(&people)
                .all(|(held, new)| held.who.id == new.who.id);
        if same && self.head > 0 {
            return;
        }
        self.people.clear();
        self.ids.clear();
        self.more = None;
        self.add((people, pages));
        self.head = self.people.len();
    }

    fn add(&mut self, (people, pages): Lot) {
        let new = people
            .into_iter()
            .filter(|person| self.ids.insert(person.who.id.clone()));
        self.people.extend(new);
        self.pages = pages;
    }
}

pub struct People {
    /// The list on show.
    around: Option<Around>,
    lists: Recent<Around, List>,
    /// Who the account on show is, once anyone knows.
    who: Option<Contributor>,
    /// Whether the list is asked for while nobody is signed in who could read it.
    waiting: bool,
    /// Why the list on show cannot be asked for at all.
    refused: Option<String>,
    profile: Entity<Profile>,
    session: Entity<Session>,
    io: Io,
    /// Reads who the account is when no profile page tells.
    naming: Option<Task<()>>,
}

impl People {
    /// The lists of `session`'s provider. `profile` is the page they open from, which mostly
    /// knows already who the account is. `library` tells of the artists followed elsewhere.
    pub fn new(
        profile: Entity<Profile>,
        library: Entity<Library>,
        session: Entity<Session>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&profile, |this, _, Followed(id), cx| {
            this.outdate(&(id.clone(), Circle::Followers));
            this.outdate_own(cx);
        })
        .detach();
        cx.subscribe(&library, |this, _, event, cx| {
            if let LibraryEvent::ArtistFollowed(..) = event {
                this.outdate_own(cx);
            }
        })
        .detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                this.lists.clear();
                this.refresh(cx);
            }
            SessionEvent::SignedOut => {
                // the page may still be open, so the next sign-in reads it again
                let around = this.around.take();
                this.close();
                this.lists.clear();
                this.waiting = around.is_some();
                this.around = around;
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            around: None,
            lists: Recent::new(KEPT),
            who: None,
            waiting: false,
            refused: None,
            profile,
            session,
            io,
            naming: None,
        }
    }

    fn list(&self) -> Option<&List> {
        self.lists.get(self.around.as_ref()?)
    }

    /// The account the people are around, and which side of it they are on.
    pub fn around(&self) -> Option<(&str, Circle)> {
        self.around
            .as_ref()
            .map(|(id, circle)| (id.as_str(), *circle))
    }

    /// Who the account is, or `None` while nobody has said.
    pub fn who(&self) -> Option<&Contributor> {
        self.who.as_ref()
    }

    /// Everyone read so far, in the provider's order.
    pub fn people(&self) -> &[Follower] {
        self.list().map_or(&[], |list| &list.people)
    }

    /// Whether the first people are on their way, also while the list waits for a sign-in.
    pub fn is_loading(&self) -> bool {
        self.waiting
            || self
                .list()
                .is_some_and(|list| list.start.is_some() && list.people.is_empty())
    }

    pub fn error(&self) -> Option<&str> {
        self.refused
            .as_deref()
            .or_else(|| self.list()?.error.as_deref())
    }

    /// Whether the provider may list more people than are read so far.
    pub fn has_more(&self) -> bool {
        self.list()
            .is_some_and(|list| list.more.is_some() || list.pages.is_some())
    }

    /// Lists the people on the `circle` side of the account `id`. A kept list is up at once, and
    /// its start is read again behind that once it is out of date.
    pub fn open(&mut self, id: &str, circle: Circle, cx: &mut Context<Self>) {
        // the two sides of one account keep its name between them
        if self.around().is_none_or(|(held, _)| held != id) {
            self.who = None;
            self.naming = None;
        }
        let around = (id.to_owned(), circle);
        self.around = Some(around.clone());
        self.waiting = false;
        self.refused = None;
        cx.notify();

        // the list on show is the last one to be let go of
        let list = self.lists.remove(&around);
        let list = list.filter(|list| list.error.is_none()).unwrap_or_default();
        let current = (list.start.is_some() && !list.outdated) || list.fresh();
        self.lists.put(around.clone(), list);

        let features = self.session.read(cx).features_of(Shelf::Streaming);
        let Some(circles) = features.get::<dyn Circles>() else {
            // without anyone signed in the page waits, since the sign-in opens it again
            let session = self.session.read(cx);
            match session.client().is_some() || session.local_only() {
                true => {
                    self.refused = Some("the provider lists nobody around an account".to_owned());
                }
                false => self.waiting = true,
            }
            return;
        };
        self.name(id, cx);
        if current {
            return;
        }
        let asked = id.to_owned();
        let landing = around.clone();
        let start = self.io.load(
            async move { next(circles.circle(&asked, circle).await?).await },
            move |this, read, cx| {
                let read = crate::settled(read, cx);
                let Some(list) = this.lists.get_mut(&landing) else {
                    return;
                };
                list.start = None;
                match read {
                    Ok(lot) => list.begin(lot),
                    Err(reason) => {
                        log::warn!("people: cannot read a list: {reason}");
                        // those read before stay up without their news
                        list.error = list.people.is_empty().then_some(reason);
                    }
                }
                cx.notify();
            },
            cx,
        );
        if let Some(list) = self.lists.get_mut(&around) {
            list.start = Some(start);
            list.outdated = false;
        }
    }

    /// Reads the next page of people, unless one is on its way or nobody is left.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        let Some(around) = self.around.clone() else {
            return;
        };
        let Some(pages) = self
            .lists
            .get_mut(&around)
            .and_then(|list| list.pages.take())
        else {
            return;
        };
        let landing = around.clone();
        let more = self.io.load(
            next(pages),
            move |this, read, cx| {
                let Some(list) = this.lists.get_mut(&landing) else {
                    return;
                };
                list.more = None;
                match read {
                    Ok(lot) => list.add(lot),
                    // the listing broke on a page, and what was read stays up
                    // until the list is opened again, which then starts it over
                    Err(error) => {
                        log::warn!("people: cannot read more: {error:#}");
                        list.outdate();
                    }
                }
                cx.notify();
            },
            cx,
        );
        if let Some(list) = self.lists.get_mut(&around) {
            list.more = Some(more);
        }
        cx.notify();
    }

    /// Drops everyone listed and reads the listing again from its start.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(around) = self.around.clone() else {
            return;
        };
        self.close();
        self.lists.remove(&around);
        self.open(&around.0, around.1, cx);
    }

    /// Has the list `around` read again the next time it opens.
    fn outdate(&mut self, around: &Around) {
        if let Some(list) = self.lists.get_mut(around) {
            list.outdate();
        }
    }

    /// Outdates whom the listener follows, after a follow made anywhere in the app.
    fn outdate_own(&mut self, cx: &App) {
        let own = self.session.read(cx).own_page().map(str::to_owned);
        if let Some(own) = own {
            self.outdate(&(own, Circle::Following));
        }
    }

    /// Finds out who the account `id` is, from its profile page when that is kept.
    fn name(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.who.is_some() || self.naming.is_some() {
            return;
        }
        self.who = self.profile.read(cx).known(id).cloned();
        if self.who.is_some() {
            return;
        }
        let features = self.session.read(cx).features_of(Shelf::Streaming);
        let Some(profiles) = features.get::<dyn Profiles>() else {
            return;
        };
        let asked = id.to_owned();
        self.naming = Some(self.io.load(
            async move { profiles.account(&asked).await },
            |this, read, cx| {
                this.naming = None;
                let around = this.around.as_ref().map(|(id, _)| id.clone());
                this.who = read
                    .inspect_err(|error| {
                        log::warn!("people: cannot read whose list this is: {error:#}");
                    })
                    .ok()
                    .or_else(|| around.map(Contributor::unnamed));
                cx.notify();
            },
            cx,
        ));
    }

    /// Leaves the list on show, which stays kept.
    fn close(&mut self) {
        self.naming = None;
        self.around = None;
        self.who = None;
        self.waiting = false;
        self.refused = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lot(ids: &[&str]) -> Lot {
        let people = ids
            .iter()
            .map(|id| Follower {
                who: Contributor::unnamed((*id).to_owned()),
                artist: None,
            })
            .collect();
        (people, None)
    }

    #[test]
    fn a_list_that_starts_as_before_keeps_what_was_read_after_it() {
        let ids = |list: &List| -> Vec<String> {
            let ids = list.people.iter().map(|person| person.who.id.clone());
            ids.collect()
        };
        let mut list = List::default();
        list.begin(lot(&["a", "b"]));
        list.add(lot(&["b", "c"]));

        list.begin(lot(&["a", "b"]));
        assert_eq!(ids(&list), ["a", "b", "c"]);

        // someone left, and what came after moved up
        list.begin(lot(&["b", "c"]));
        assert_eq!(ids(&list), ["b", "c"]);

        // someone past the first page may have left, which the first page does not tell
        list.add(lot(&["d"]));
        list.outdate();
        list.begin(lot(&["b", "c"]));
        assert_eq!(ids(&list), ["b", "c"]);
    }
}
