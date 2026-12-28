//! The pages of accounts, the listener's own and anyone else's: who it is, what it shows to everyone,
//! the people around it and whether the listener follows it. A follow stays in step with the artists
//! in the library, since an account that puts out music is one of them.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context as _, Result};
use music::features::{AccountFollows, Circles, Profiles as Reader};
use music::{Circle, Follower, ItemId, Pages, SavedArtist, UserDetail};

use crate::borrowed;
use crate::library::Libraries;
use crate::models::{AccountCard, Item, Shelf};
use crate::opened::{Read, Recent};
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora};

/// The page of an account, with only what the account shows to the listener.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ProfileDetail {
    pub account: AccountCard,
    /// Whether it is the page of the account it is read with.
    pub own: bool,
    /// The unique name others find the account by, without a leading `@`.
    pub handle: Option<String>,
    /// What the account wrote about itself, as plain text.
    pub about: Option<String>,
    /// The link that opens the page on the service.
    pub url: Option<String>,
    /// A wide picture for the top of the page.
    pub banner: Option<String>,
    /// Nothing where the service does not say.
    pub followers: Option<u64>,
    pub following: Option<u64>,
    /// Whether `profile_people` can list who those are.
    pub listed: bool,
    /// Whether the listener follows the account, or nothing where they cannot change that.
    pub followed: Option<bool>,
    /// The artist page of the same account, for one that also puts out music.
    pub artist_id: Option<String>,
    pub shelves: Vec<Shelf>,
}

/// One side of who follows whom around an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ProfileCircle {
    Followers,
    Following,
}

impl From<ProfileCircle> for Circle {
    fn from(circle: ProfileCircle) -> Self {
        match circle {
            ProfileCircle::Followers => Self::Followers,
            ProfileCircle::Following => Self::Following,
        }
    }
}

/// People around an account, in the service's order.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct PeoplePage {
    /// Each is an account, or an artist where that page stands for them.
    pub people: Vec<Item>,
    /// Whether the service may list more after them.
    pub more: bool,
}

/// Where a page lands while the covers of its playlists are on their way. Called from a background
/// thread.
#[uniffi::export(with_foreign)]
pub trait ProfileSink: Send + Sync {
    fn profile(&self, profile: ProfileDetail);
}

/// Whom a follow was of. An account and an artist of one service may share an id.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Subject {
    Account(String),
    Artist(ItemId),
}

impl Subject {
    fn is(&self, user: &UserDetail) -> bool {
        match self {
            Self::Account(id) => user.who.id == *id,
            Self::Artist(id) => user.artist.as_ref() == Some(id),
        }
    }
}

/// A follow the service agreed to.
struct Follow {
    slug: String,
    subject: Subject,
    followed: bool,
}

/// The profiles opened last and the lists of people behind them.
#[derive(Default)]
pub(crate) struct Profiles {
    users: Recent<Read<UserDetail>>,
    people: Recent<Read<Arc<Listing>>>,
    /// Every follow made since the launch, in order. A page that was asked for before one of them may
    /// not know of it yet.
    follows: Mutex<Vec<Follow>>,
    /// Held by the follow under way.
    turn: tokio::sync::Mutex<()>,
}

impl Profiles {
    pub fn forget(&self, slug: &str) {
        self.users.forget(slug);
        self.people.forget(slug);
    }

    /// Waits for the follow under way. One is made at a time, so that a later one to the same artist
    /// is also the later one in the library.
    pub async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    fn follows(&self) -> MutexGuard<'_, Vec<Follow>> {
        self.follows.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The page of `id` that `signed` read a short while ago.
    fn user(&self, slug: &str, signed: &Arc<Signed>, id: &str) -> Option<UserDetail> {
        self.users.look(slug, id, |read| {
            read.stands(signed).then(|| read.value.clone())
        })?
    }

    /// How many follows were made so far, which a read notes before it asks.
    fn moment(&self) -> usize {
        self.follows().len()
    }

    /// Holds a page whose read began at `since` and answers it with the follows made meanwhile.
    fn keep(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
        mut user: UserDetail,
        since: usize,
    ) -> UserDetail {
        // Held to the end, so a follow either is in the list here or finds the page.
        let follows = self.follows();
        for follow in follows.iter().skip(since) {
            if follow.slug == slug && follow.subject.is(&user) {
                logic::profile::follow(&mut user, follow.followed);
            }
        }
        self.users.put(slug, id, Read::new(signed, user.clone()));
        user
    }

    fn followed(&self, slug: &str, subject: Subject, followed: bool) {
        let mut follows = self.follows();
        self.users.each(slug, |read| {
            if subject.is(&read.value) {
                logic::profile::follow(&mut read.value, followed);
            }
        });
        // The lists of people do not have the change yet.
        self.people.forget(slug);
        follows.push(Follow {
            slug: slug.to_owned(),
            subject,
            followed,
        });
    }

    /// Notes that the listener followed an artist or stopped, which the page of the same account shows.
    pub fn artist_followed(&self, slug: &str, id: &str, followed: bool) {
        self.followed(slug, Subject::Artist(ItemId::provider(id)), followed);
    }

    /// The people on the `circle` side of `id`, as far as `signed` read them a short while ago.
    fn listing(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
        circle: ProfileCircle,
    ) -> Option<Arc<Listing>> {
        self.people.look(slug, &people_key(id, circle), |read| {
            read.stands(signed).then(|| read.value.clone())
        })?
    }
}

/// What the people on the `circle` side of `id` are held under.
fn people_key(id: &str, circle: ProfileCircle) -> String {
    format!("{circle:?} {id}")
}

/// The people on one side of an account as far as they are read.
struct Listing {
    listed: Mutex<Listed>,
    /// The part the service has not handed out yet. Held while a page is read, so two calls never
    /// read the same one.
    rest: tokio::sync::Mutex<Option<Pages<Follower>>>,
}

struct Listed {
    people: Vec<Follower>,
    /// The ids in `people`, since a listing that shifts between two pages repeats someone.
    ids: HashSet<String>,
    more: bool,
}

impl Listing {
    fn new(pages: Pages<Follower>) -> Self {
        Self {
            listed: Mutex::new(Listed {
                people: Vec::new(),
                ids: HashSet::new(),
                more: true,
            }),
            rest: tokio::sync::Mutex::new(Some(pages)),
        }
    }

    fn listed(&self) -> MutexGuard<'_, Listed> {
        self.listed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether another page has to be read for a list that shows `known` people.
    fn short_of(&self, known: usize) -> bool {
        let listed = self.listed();
        listed.more && listed.people.len() <= known
    }

    /// Reads on until there is somebody after the first `known`, or nobody is left. A page that breaks
    /// ends the listing.
    async fn read_past(&self, known: usize) -> Result<()> {
        let mut rest = self.rest.lock().await;
        while self.short_of(known) {
            let read = match rest.take() {
                Some(pages) => logic::profile::next(pages).await,
                None => Ok((Vec::new(), None)),
            };
            let mut listed = self.listed();
            listed.more = matches!(&read, Ok((_, Some(_))));
            let (people, pages) = read?;
            for person in people {
                if listed.ids.insert(person.who.id.clone()) {
                    listed.people.push(person);
                }
            }
            *rest = pages;
        }
        Ok(())
    }

    /// The people after the first `known`.
    fn page(&self, accounts: &Accounts, slug: &str, known: usize) -> PeoplePage {
        let listed = self.listed();
        let copier = accounts.copier(slug);
        PeoplePage {
            people: listed
                .people
                .iter()
                .skip(known)
                .map(|person| copier.person(person))
                .collect(),
            more: listed.more,
        }
    }
}

/// The page of `user` as the app shows it.
fn detail(accounts: &Accounts, slug: &str, signed: &Signed, user: &UserDetail) -> ProfileDetail {
    let copier = accounts.copier(slug);
    ProfileDetail {
        account: copier.account(&user.who),
        own: signed
            .account
            .page
            .as_ref()
            .is_some_and(|own| own.id == user.who.id),
        handle: user.handle.clone(),
        about: user.about.clone(),
        url: user.url.clone(),
        banner: user.banner.clone(),
        followers: user.followers,
        following: user.following,
        listed: signed.features.has::<dyn Circles>(),
        followed: user
            .followed
            .filter(|_| signed.features.has::<dyn AccountFollows>()),
        artist_id: user.artist.as_ref().map(ItemId::to_string),
        shelves: user
            .shelves
            .iter()
            .map(|shelf| copier.shelf(logic::profile::title(shelf.kind), &shelf.items, None))
            .filter(|shelf| !shelf.items.is_empty())
            .collect(),
    }
}

/// Gives the playlists of `user` without a picture the one the library has for them, and says whether
/// any is still without.
fn dress(user: &mut UserDetail, library: &Libraries, slug: &str) -> bool {
    let known = library.lists(slug).playlists;
    let mut bare = false;
    let items = user.shelves.iter_mut().flat_map(|shelf| &mut shelf.items);
    for playlist in borrowed::among(items).filter(|playlist| playlist.cover.is_none()) {
        playlist.cover = known
            .iter()
            .find(|own| own.id == playlist.id)
            .and_then(|own| own.cover.clone());
        bare |= playlist.cover.is_none();
    }
    bare
}

/// The artist the account `id` stands for, read from its page.
async fn artist_of(signed: &Signed, id: &str) -> Option<SavedArtist> {
    let user = signed.features.get::<dyn Reader>()?.user(id).await;
    let user = user
        .inspect_err(|error| log::warn!("profile: cannot read who is followed: {error:#}"))
        .ok()?;
    logic::profile::as_artist(&user)
}

#[uniffi::export]
impl Sonora {
    /// The page of an account that was read a short while ago, or nothing. It asks nobody, so a page can
    /// call it before it draws.
    pub fn kept_profile(&self, provider: String, id: String) -> Option<ProfileDetail> {
        let signed = self.accounts.signed(&provider).ok()?;
        let user = self.pages.profiles.user(&provider, &signed, &id)?;
        Some(detail(&self.accounts, &provider, &signed, &user))
    }

    /// Reads the page of an account anew. `Account::page` is the id of the listener's own. While
    /// covers for its playlists are borrowed from their songs, the page without them is in `sink`.
    pub async fn profile(
        &self,
        provider: String,
        id: String,
        sink: Arc<dyn ProfileSink>,
    ) -> Result<ProfileDetail, CoreError> {
        let (accounts, profiles) = (self.accounts.clone(), self.pages.profiles.clone());
        let library = self.pages.library.clone();
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let reader = signed
                .features
                .get::<dyn Reader>()
                .context("the provider keeps no account pages")?;
            let since = profiles.moment();
            let mut user = reader.user(&id).await?;
            if dress(&mut user, &library, &provider) {
                user = profiles.keep(&provider, &signed, &id, user, since);
                sink.profile(detail(&accounts, &provider, &signed, &user));
                let items = user.shelves.iter_mut().flat_map(|shelf| &mut shelf.items);
                borrowed::covers(&*signed.api, borrowed::among(items)).await;
            }
            let user = profiles.keep(&provider, &signed, &id, user, since);
            Ok(detail(&accounts, &provider, &signed, &user))
        })
        .await
    }

    /// Follows an account or stops following it. `kept_profile` counts the listener in once this
    /// returns, and an account that puts out music is an artist in the library then too.
    pub async fn set_profile_followed(
        &self,
        provider: String,
        id: String,
        followed: bool,
    ) -> Result<(), CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let follows = signed
                .features
                .get::<dyn AccountFollows>()
                .context("the provider follows no accounts")?;
            let _turn = pages.profiles.turn().await;
            let artist = match pages.profiles.user(&provider, &signed, &id) {
                Some(user) => logic::profile::as_artist(&user),
                None => artist_of(&signed, &id).await,
            };
            follows.set_user_followed(&id, followed).await?;
            if !accounts.holds(&provider, &signed) {
                return Ok(());
            }
            pages
                .profiles
                .followed(&provider, Subject::Account(id), followed);
            if let Some(artist) = artist {
                pages.artist_followed(&provider, &signed, artist, followed);
            }
            Ok(())
        })
        .await
    }

    /// The people around an account as far as they were read a short while ago, or nothing. It asks
    /// nobody, so a page can call it before it draws.
    pub fn kept_profile_people(
        &self,
        provider: String,
        id: String,
        circle: ProfileCircle,
    ) -> Option<PeoplePage> {
        let signed = self.accounts.signed(&provider).ok()?;
        let listing = self
            .pages
            .profiles
            .listing(&provider, &signed, &id, circle)?;
        Some(listing.page(&self.accounts, &provider, 0)).filter(|page| !page.people.is_empty())
    }

    /// The people around an account after the first `known`, which the app shows already. It asks the
    /// service only when none of those are read yet. A list that breaks on a later page ends there.
    pub async fn profile_people(
        &self,
        provider: String,
        id: String,
        circle: ProfileCircle,
        known: u32,
    ) -> Result<PeoplePage, CoreError> {
        let (accounts, profiles) = (self.accounts.clone(), self.pages.profiles.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let known = known as usize;
            let listing = match profiles.listing(&provider, &signed, &id, circle) {
                Some(listing) => listing,
                None => {
                    let circles = signed
                        .features
                        .get::<dyn Circles>()
                        .context("the provider lists nobody around an account")?;
                    let pages = circles.circle(&id, circle.into()).await?;
                    let listing = Arc::new(Listing::new(pages));
                    let read = Read::new(&signed, listing.clone());
                    profiles
                        .people
                        .put(&provider, &people_key(&id, circle), read);
                    listing
                }
            };
            if let Err(error) = listing.read_past(known).await {
                // The next look starts the listing over.
                profiles.people.take(&provider, &people_key(&id, circle));
                if known == 0 {
                    return Err(error);
                }
                log::warn!("profile: cannot list more people: {error:#}");
            }
            Ok(listing.page(&accounts, &provider, known))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use music::features::Features;
    use music::{Contributor, Page, Shape};

    use super::*;
    use crate::player::tests::{FakeFactory, NoCatalogue};

    fn signed() -> Arc<Signed> {
        Arc::new(Signed {
            api: Arc::new(NoCatalogue::default()),
            playback: Arc::new(FakeFactory(Default::default())),
            shape: Shape::Saved,
            features: Features::default(),
            account: crate::Account {
                slug: "one".into(),
                kind: "one".into(),
                service: "one".into(),
                name: "Ada".into(),
                avatar: None,
                profile: Some("ada".into()),
                page: None,
                authenticated: true,
                away: false,
                opening: false,
                catalog: false,
                downloads: false,
            },
            person: "Ada".into(),
        })
    }

    fn user(id: &str, artist: Option<&str>) -> UserDetail {
        UserDetail {
            who: Contributor::unnamed(id),
            followers: Some(7),
            followed: Some(false),
            artist: artist.map(ItemId::provider),
            ..UserDetail::default()
        }
    }

    #[test]
    fn a_follow_reaches_pages_held_and_pages_on_their_way() {
        let (profiles, signed) = (Profiles::default(), signed());
        let shown = |id: &str| {
            let user = profiles.user("one", &signed, id).unwrap();
            (user.followed, user.followers)
        };
        let since = profiles.moment();
        profiles.keep("one", &signed, "7", user("7", Some("42")), since);
        profiles.artist_followed("one", "42", true);
        assert_eq!(shown("7"), (Some(true), Some(8)));

        // The service answered before the follow and the answer lands after it.
        let late = profiles.keep("one", &signed, "7", user("7", Some("42")), since);
        assert_eq!((late.followed, late.followers), (Some(true), Some(8)));
        // An account that shares its id with the artist is somebody else.
        profiles.keep("one", &signed, "42", user("42", None), since);
        assert_eq!(shown("42"), (Some(false), Some(7)));
        // One that was asked for since knows of it.
        let mut fresh = user("7", Some("42"));
        logic::profile::follow(&mut fresh, true);
        profiles.keep("one", &signed, "7", fresh, profiles.moment());
        assert_eq!(shown("7"), (Some(true), Some(8)));
    }

    #[tokio::test]
    async fn people_are_read_on_only_past_the_known_ones() {
        let lot = |ids: &[&str]| {
            let person = |id: &&str| Follower {
                who: Contributor::unnamed(*id),
                artist: None,
            };
            Ok(Page {
                total: None,
                items: ids.iter().map(person).collect(),
            })
        };
        let (sender, pages) = tokio::sync::mpsc::channel(8);
        let lots = [
            lot(&["a", "b"]),
            lot(&[]),
            lot(&["b", "c"]),
            Err(anyhow::anyhow!("the page broke")),
        ];
        for lot in lots {
            sender.send(lot).await.unwrap();
        }
        let listing = Listing::new(pages);
        let held = || listing.listed().people.len();

        listing.read_past(0).await.unwrap();
        listing.read_past(1).await.unwrap();
        assert_eq!((held(), listing.short_of(1)), (2, false));
        listing.read_past(2).await.unwrap();
        assert_eq!(held(), 3);
        assert!(listing.read_past(3).await.is_err());
        assert_eq!((held(), listing.listed().more), (3, false));
    }
}
