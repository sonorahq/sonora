//! The accounts on one side of who follows whom around an account, read a page at a time as the
//! listener nears the end of those already up.

use std::collections::HashSet;

use anyhow::Result;
use gpui::{App, Context, Entity, Task};
use logic::library::Shelf;
use music::features::{Circles, Profiles};
use music::{Circle, Contributor, Follower, Pages};

use crate::{Io, Profile, Session, SessionEvent};

/// The people a read brought in, and the rest of the listing while more may follow.
type Lot = (Vec<Follower>, Option<Pages<Follower>>);

pub struct People {
    /// The account the people are around, and which side of it they are on.
    around: Option<(String, Circle)>,
    /// Who that account is, once anyone knows.
    who: Option<Contributor>,
    people: Vec<Follower>,
    /// The ids in `people`, since a listing that shifts between two pages repeats someone.
    ids: HashSet<String>,
    /// The rest of the listing. It is taken while a page is read.
    pages: Option<Pages<Follower>>,
    loading: bool,
    /// Whether the list is asked for while nobody is signed in who could read it.
    waiting: bool,
    reading: bool,
    error: Option<String>,
    profile: Entity<Profile>,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    /// Reads who the account is when the profile page does not hold it.
    naming: Option<Task<()>>,
}

impl People {
    /// The lists of `session`'s provider. `profile` is the page they open from, which mostly
    /// knows already who the account is.
    pub fn new(
        profile: Entity<Profile>,
        session: Entity<Session>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => this.refresh(cx),
            SessionEvent::SignedOut => {
                // the page may still be open, so the next sign-in reads it again
                let around = this.around.take();
                this.clear();
                this.waiting = around.is_some();
                this.around = around;
                cx.notify();
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            around: None,
            who: None,
            people: Vec::new(),
            ids: HashSet::new(),
            pages: None,
            loading: false,
            waiting: false,
            reading: false,
            error: None,
            profile,
            session,
            io,
            task: None,
            naming: None,
        }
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
        &self.people
    }

    /// Whether the first people are on their way, also while the list waits for a sign-in.
    pub fn is_loading(&self) -> bool {
        self.loading || self.waiting
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether the provider may list more people than are read so far.
    pub fn has_more(&self) -> bool {
        self.reading || self.pages.is_some()
    }

    /// Lists the people on the `circle` side of the account `id`, unless they are up already.
    pub fn open(&mut self, id: &str, circle: Circle, cx: &mut Context<Self>) {
        if self.around() == Some((id, circle)) && self.error.is_none() && !self.waiting {
            return;
        }
        // the two sides of one account keep its name between them
        let who = self
            .who
            .take()
            .filter(|_| self.around().is_some_and(|(held, _)| held == id));
        self.clear();
        self.around = Some((id.to_owned(), circle));
        self.who = who;
        cx.notify();

        let features = self.session.read(cx).features_of(Shelf::Streaming);
        let Some(circles) = features.get::<dyn Circles>() else {
            // without anyone signed in the page waits, since the sign-in opens it again
            let session = self.session.read(cx);
            match session.client().is_some() || session.local_only() {
                true => {
                    self.error = Some("the provider lists nobody around an account".to_owned());
                }
                false => self.waiting = true,
            }
            return;
        };
        self.name(id, cx);
        self.loading = true;
        let asked = id.to_owned();
        self.task = Some(self.io.load(
            async move { next(circles.circle(&asked, circle).await?).await },
            |this, read, cx| {
                this.loading = false;
                match crate::settled(read, cx) {
                    Ok(lot) => this.take(lot),
                    Err(reason) => this.error = Some(reason),
                }
                cx.notify();
            },
            cx,
        ));
    }

    /// Reads the next page of people, unless one is on its way or nobody is left.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        let Some(pages) = self.pages.take() else {
            return;
        };
        self.reading = true;
        self.task = Some(self.io.load(
            next(pages),
            |this, read, cx| {
                this.reading = false;
                match read {
                    Ok(lot) => this.take(lot),
                    // the listing broke on a page, and what was read stays up
                    Err(error) => log::warn!("people: cannot read more: {error:#}"),
                }
                cx.notify();
            },
            cx,
        ));
        cx.notify();
    }

    /// Drops everyone listed and reads the listing again from its start.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some((id, circle)) = self.around.clone() else {
            return;
        };
        self.clear();
        self.open(&id, circle, cx);
    }

    /// Finds out who the account `id` is, from its profile page when that holds it.
    fn name(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.who.is_some() {
            return;
        }
        self.who = self.held(id, cx);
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

    /// The account `id` as its profile page shows it, when that is the page last open.
    fn held(&self, id: &str, cx: &App) -> Option<Contributor> {
        let profile = self.profile.read(cx);
        let user = profile.user().filter(|_| profile.id() == Some(id))?;
        Some(user.who.clone())
    }

    fn take(&mut self, (people, pages): Lot) {
        let new = people
            .into_iter()
            .filter(|person| self.ids.insert(person.who.id.clone()));
        self.people.extend(new);
        self.pages = pages;
    }

    fn clear(&mut self) {
        self.task = None;
        self.naming = None;
        self.around = None;
        self.who = None;
        self.people.clear();
        self.ids.clear();
        self.pages = None;
        self.loading = false;
        self.waiting = false;
        self.reading = false;
        self.error = None;
    }
}

/// The next page that holds anyone. An empty one draws no row that could ask for the page after
/// it, so it is passed over.
async fn next(mut pages: Pages<Follower>) -> Result<Lot> {
    while let Some(page) = pages.recv().await {
        let page = page?;
        if !page.items.is_empty() {
            return Ok((page.items, Some(pages)));
        }
    }
    Ok((Vec::new(), None))
}
