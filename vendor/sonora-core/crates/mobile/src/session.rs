//! The providers the app carries, the accounts signed in to them and the sign-ins under way.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::{Context as _, Result};
use futures::future::{AbortHandle, Abortable, Aborted};
use music::features::Profiles;
use music::{
    Features, LyricsProvider, MusicApi, MusicProvider, PlaybackFactory, ProviderSession, Shape,
    SignIn, SignInFailure, SignInProblem, TrackId,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, watch};

use crate::connect::{self, Network};
use crate::history::{self, History};
use crate::models::{AccountCard, Copier, Kept};
use crate::player::Command;
use crate::settings::Settings;
use crate::{CoreError, NotSignedIn, Sonora};

mod away;
mod shown;
#[cfg(test)]
mod tests;

pub use away::AccountWatcher;
pub(crate) use away::Renewal;

/// How many tracks the pool remembers. A track is a few hundred bytes, so this is a few
/// megabytes at most.
const POOLED: usize = 30_000;

/// What the page Spotify sends the browser to says once the sign-in went through. The app closes
/// it moments later.
const SPOTIFY_THROUGH: &str = "Signed in to Spotify. Going back to Sonora.";

/// A streaming service or a server the app can sign in to.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Service {
    /// The account a sign-in goes to. A service that keeps several accounts names an empty one
    /// here once the ones before it are taken.
    pub slug: String,
    /// The same for every account of the service, unlike `slug`.
    pub kind: String,
    pub name: String,
    pub methods: Vec<SignInMethod>,
    /// How a `Secret` sign-in runs in a web page, when the service has one.
    pub web: Option<WebSignIn>,
    /// Whether a `Credentials` sign-in may leave the password out, and with the username left out
    /// too asks for a code to approve on another device.
    pub quick_connect: bool,
    /// Whether another account can be added beside those signed in to already.
    pub several: bool,
}

/// A sign-in kept on the phone, whether or not its service answers right now.
#[derive(Clone, Debug, uniffi::Record)]
pub struct KeptAccount {
    pub slug: String,
    pub kind: String,
    pub service: String,
    /// What tells it apart from the other accounts of its service, when the provider knows.
    pub label: Option<String>,
    /// Whether it is a session without an account.
    pub guest: bool,
    /// What the server was signed in to with, where that can be changed.
    pub connection: Option<ServerConnection>,
    /// Whether it can be limited to some libraries of its server.
    pub has_libraries: bool,
    /// The accounts and channels the sign-in can act as, when there is more than one.
    pub identities: Vec<Identity>,
}

/// How a server was signed in to. The password stays in the core, and a sign-in that leaves it
/// empty keeps it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ServerConnection {
    pub server: String,
    pub username: String,
    pub name: Option<String>,
}

/// An account or a channel a kept sign-in can act as.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub detail: Option<String>,
    pub active: bool,
}

/// A library of a server.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ServerLibrary {
    pub id: i64,
    pub name: Option<String>,
    pub chosen: bool,
    /// Whether it was chosen once and the server has it no longer.
    pub missing: bool,
}

/// The libraries of a server. With none chosen the account reads all of them.
#[derive(Clone, Debug, uniffi::Record)]
pub struct ServerLibraries {
    pub all: Vec<ServerLibrary>,
    /// Whether more than one can be chosen.
    pub several: bool,
}

/// A way a service lets the listener in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SignInMethod {
    /// The service's own flow, which asks through prompts for a page to open or a code to type.
    Default,
    /// Without an account.
    Anonymous,
    /// The cookies of a web sign-in, or a token pasted by hand.
    Secret,
    /// The address, username and password of a server.
    Credentials,
}

/// A sign-in as the listener filled it in.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum SignInRequest {
    Default,
    Anonymous,
    Secret,
    /// An empty password keeps the one stored for the account, and `name` is what the listener
    /// calls the server.
    Credentials {
        server: String,
        username: String,
        password: String,
        name: Option<String>,
    },
}

/// A cookie sign-in the app runs in a web view. `url` opens first. The listener is through once
/// the cookies for `domain` carry one of the `proof` names, and the header those cookies make
/// answers the `Secret` prompt.
#[derive(Clone, Debug, uniffi::Record)]
pub struct WebSignIn {
    pub url: String,
    pub landing: String,
    pub domain: String,
    pub proof: Vec<String>,
    pub agent: Option<String>,
    pub style: Option<String>,
}

/// An account the app is signed in to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Account {
    pub slug: String,
    /// The slug of the service, the same for each of its accounts.
    pub kind: String,
    pub service: String,
    /// Whose it is, or for one of several servers what tells it from the others.
    pub name: String,
    pub avatar: Option<String>,
    /// Who is signed in, by the service's own id. Nothing for an account that is away and was last
    /// opened by a version of the app that did not write it down.
    #[serde(default)]
    pub profile: Option<String>,
    /// The listener's own page, which `profile` reads. Nothing for a guest and for a service that keeps
    /// no such pages. Written down like the name, so the way there does not come and go.
    #[serde(default)]
    pub page: Option<AccountCard>,
    /// False for a guest session, which browses and plays but has no library.
    pub authenticated: bool,
    /// Whether there is no session yet. The account is kept meanwhile and comes back by itself.
    /// What is asked of it fails as offline, or waits while `opening` is set.
    #[serde(skip)]
    pub away: bool,
    /// Whether the first try of this launch to open the account is still under way, so nobody
    /// knows whether its service can be reached.
    #[serde(skip)]
    pub opening: bool,
    /// Whether its library holds everything the server has, with the favorites as a part of it.
    /// Written down like the name, so the library page has its rows before the session is back.
    #[serde(default)]
    pub catalog: bool,
    /// Whether its songs can be downloaded, written down for the same reason.
    #[serde(default)]
    pub downloads: bool,
}

/// What the choices of an `Accounts` prompt are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AccountKind {
    /// Accounts one browser session is signed in to at once.
    Session,
    /// Profiles inside one account.
    Profile,
    /// Servers one account can use.
    Server,
    /// Libraries one server has.
    Library,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct AccountChoice {
    pub id: String,
    pub name: String,
    pub detail: Option<String>,
}

/// What a running sign-in asks the listener for. `Accounts` and `Secret` wait for an answer
/// through `answer_sign_in`. The others only show something and the provider notices the rest.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum SignInPrompt {
    Accounts {
        kind: AccountKind,
        choices: Vec<AccountChoice>,
    },
    Code {
        code: String,
        url: String,
    },
    Url {
        url: String,
    },
    Window {
        url: String,
    },
    Secret,
}

/// Where a running sign-in sends its prompts. Called from a background thread.
#[uniffi::export(with_foreign)]
pub trait SignInPrompts: Send + Sync {
    fn prompt(&self, prompt: SignInPrompt);
}

/// A signed-in account's catalogue, engine factory and what the provider told about it.
pub(crate) struct Signed {
    pub api: Arc<dyn MusicApi>,
    pub playback: Arc<dyn PlaybackFactory>,
    pub shape: Shape,
    pub features: Features,
    pub account: Account,
    /// Whose account it is, as others may see it. The name of the account may be that of a server.
    pub person: String,
}

/// The page of the account a session belongs to. `Account::name` may be that of a server, so it says
/// itself whose it is.
fn own_page(slug: &str, session: &ProviderSession) -> Option<AccountCard> {
    if !session.authenticated || !session.features.has::<dyn Profiles>() {
        return None;
    }
    Some(AccountCard {
        provider: slug.to_owned(),
        id: session.profile.page.clone()?,
        name: session.profile.display_name.clone(),
        cover: session.profile.avatar.clone(),
    })
}

/// The tracks handed to the app, kept whole so a play request can name them by id alone.
#[derive(Default)]
struct Pool {
    tracks: HashMap<(String, TrackId), Kept>,
    order: VecDeque<(String, TrackId)>,
}

/// A sign-in under way: where its answers go, and what makes it stop.
struct Attempt {
    input: UnboundedSender<String>,
    stop: AbortHandle,
}

pub(crate) struct Accounts {
    /// Every account slot. The slots of a service that keeps several stand together.
    providers: Mutex<Vec<Arc<dyn MusicProvider>>>,
    pub settings: Arc<Settings>,
    /// The listening history, which learns here whose plays an account's older ones are.
    pub history: OnceLock<Arc<History>>,
    signed: Mutex<HashMap<String, Arc<Signed>>>,
    /// The account the pages were last asked to show.
    chosen: Mutex<Option<String>>,
    /// How often each account was signed out. A session asked for before such a moment and granted
    /// after it is given back instead of kept.
    departures: Mutex<HashMap<String, u64>>,
    /// The kept accounts that have no session since the launch.
    away: Mutex<HashMap<String, Account>>,
    /// Those of them whose first `restore` has not ended.
    opening: Mutex<HashSet<String>>,
    /// What plays the downloads of an account that is away.
    offline: Mutex<HashMap<String, Arc<dyn PlaybackFactory>>>,
    /// The devices of the accounts that may have to play on one.
    networks: Mutex<HashMap<String, Arc<Network>>>,
    /// Counts every time an account came, went or got a new session.
    changes: watch::Sender<u64>,
    /// Looks lyrics up with the session the Spotify account is signed in with.
    spotify_lyrics: Arc<dyn LyricsProvider>,
    attempts: Mutex<HashMap<String, Arc<Attempt>>>,
    /// Held by whatever signs a service in or brings its session back, so the next one starts once
    /// it let go of its port and of the kept sign-in.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    watcher: Mutex<Option<Arc<dyn AccountWatcher>>>,
    /// Makes the look after the accounts due at once.
    nudge: Notify,
    /// Where an account's name is kept for a launch without a network, beside its sign-in.
    folder: Option<fn(&str) -> PathBuf>,
    pool: Mutex<Pool>,
    /// The playlists of which only the first page was read, by account and id.
    partial: Mutex<HashSet<(String, String)>>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Accounts {
    /// Builds every provider the phone carries. They read their folders from the environment,
    /// so this runs after the app's folders are known.
    pub fn new(settings: Settings) -> Self {
        let spotify = spotify::SpotifyProvider::from_env()
            .with_browser_confirmation(|| SPOTIFY_THROUGH.to_owned());
        let spotify_lyrics = Arc::new(spotify.lyrics());
        let services: Vec<Arc<dyn MusicProvider>> = vec![
            Arc::new(youtube::YouTubeProvider::new()),
            Arc::new(spotify),
            Arc::new(crate::apple::PhoneApple::new()),
            Arc::new(tidal::TidalProvider::new()),
            Arc::new(deezer::DeezerProvider::new()),
            Arc::new(soundcloud::SoundCloudProvider::new()),
            Arc::new(subsonic::SubsonicProvider::new()),
            Arc::new(jellyfin::JellyfinProvider::new()),
            Arc::new(plex::PlexProvider::new()),
        ];
        let mut providers = Vec::new();
        for service in services {
            let siblings = service.siblings();
            providers.push(service);
            providers.extend(siblings);
        }
        Self::with(
            providers,
            settings,
            spotify_lyrics,
            Some(music::credentials::dir),
        )
    }

    fn with(
        providers: Vec<Arc<dyn MusicProvider>>,
        settings: Settings,
        spotify_lyrics: Arc<dyn LyricsProvider>,
        folder: Option<fn(&str) -> PathBuf>,
    ) -> Self {
        Self {
            providers: Mutex::new(providers),
            settings: Arc::new(settings),
            history: OnceLock::new(),
            signed: Mutex::default(),
            chosen: Mutex::default(),
            departures: Mutex::default(),
            away: Mutex::default(),
            opening: Mutex::default(),
            offline: Mutex::default(),
            networks: Mutex::default(),
            changes: watch::Sender::new(0),
            spotify_lyrics,
            attempts: Mutex::default(),
            turns: Mutex::default(),
            watcher: Mutex::default(),
            nudge: Notify::new(),
            folder,
            pool: Mutex::default(),
            partial: Mutex::default(),
        }
    }

    /// Accounts of `providers` that keep no names, for tests.
    #[cfg(test)]
    pub fn of(providers: Vec<Arc<dyn MusicProvider>>) -> Self {
        Self::with(
            providers,
            Settings::for_test(),
            Arc::new(youtube::YouTubeLyrics::new()),
            None,
        )
    }

    #[cfg(test)]
    pub fn put(&self, slug: &str, signed: Signed) {
        held(&self.signed).insert(slug.to_owned(), Arc::new(signed));
    }

    pub fn providers(&self) -> Vec<Arc<dyn MusicProvider>> {
        held(&self.providers).clone()
    }

    /// The slot of `kind` the next sign-in goes to, which is made when every one is taken.
    fn vacant(&self, first: &Arc<dyn MusicProvider>) -> Arc<dyn MusicProvider> {
        if !first.keeps_several() {
            return first.clone();
        }
        let mut providers = held(&self.providers);
        let of_kind = |provider: &&Arc<dyn MusicProvider>| provider.kind() == first.kind();
        if let Some(empty) = providers
            .iter()
            .filter(of_kind)
            .find(|provider| !provider.stored())
        {
            return empty.clone();
        }
        let Some(spare) = first.spare() else {
            return first.clone();
        };
        let after = providers
            .iter()
            .rposition(|provider| provider.kind() == first.kind())
            .map_or(0, |last| last + 1);
        providers.insert(after, spare.clone());
        spare
    }

    pub fn services(&self) -> Vec<Service> {
        self.providers()
            .iter()
            .filter(|provider| provider.slug() == provider.kind())
            .map(|provider| Service {
                slug: self.vacant(provider).slug().to_owned(),
                kind: provider.kind().to_owned(),
                name: provider.name().to_owned(),
                methods: provider.sign_in_options().iter().map(method).collect(),
                web: provider.web_sign_in().map(|web| WebSignIn {
                    url: web.url.to_owned(),
                    landing: web.landing.to_owned(),
                    domain: web.domain.to_owned(),
                    proof: web.proof.iter().map(|name| (*name).to_owned()).collect(),
                    agent: web.agent.map(str::to_owned),
                    style: web.style.map(str::to_owned),
                }),
                quick_connect: provider.kind() == "jellyfin",
                several: provider.keeps_several(),
            })
            .collect()
    }

    /// Every sign-in kept on the phone. Two of one service that go by the same name are told
    /// apart by a number.
    pub fn kept(&self) -> Vec<KeptAccount> {
        let mut named: HashMap<(&str, String), usize> = HashMap::new();
        self.providers()
            .iter()
            .filter(|provider| provider.stored() || provider.stored_guest())
            .map(|provider| {
                let label = provider
                    .account_name()
                    .filter(|name| !name.is_empty())
                    .map(|name| {
                        let count = named.entry((provider.kind(), name.clone())).or_default();
                        *count += 1;
                        if *count > 1 {
                            format!("{name} {count}")
                        } else {
                            name
                        }
                    });
                let identities = provider.identities();
                KeptAccount {
                    slug: provider.slug().to_owned(),
                    kind: provider.kind().to_owned(),
                    service: provider.name().to_owned(),
                    label,
                    guest: provider.stored_guest(),
                    connection: provider.connection().map(
                        |music::Connection {
                             server,
                             username,
                             name,
                         }| {
                            ServerConnection {
                                server,
                                username,
                                name,
                            }
                        },
                    ),
                    has_libraries: provider.has_libraries(),
                    identities: match identities.len() {
                        0 | 1 => Vec::new(),
                        _ => identities.into_iter().map(Into::into).collect(),
                    },
                }
            })
            .collect()
    }

    async fn libraries(&self, slug: &str) -> Result<ServerLibraries> {
        let provider = self.provider(slug)?;
        let chosen = provider.chosen_libraries();
        let music::Libraries { all, several } = provider.libraries().await?;
        Ok(listed(all, &chosen, several))
    }

    /// Limits the account `slug` to the libraries `ids`, or to none, and opens it anew.
    async fn choose_libraries(&self, slug: &str, ids: &[i64]) -> Result<Option<Account>> {
        let provider = self.provider(slug)?;
        // A chosen library the server lost keeps its name, so the choice never widens by itself.
        let mut known = provider.chosen_libraries();
        if ids
            .iter()
            .any(|id| known.iter().all(|library| library.id != *id))
        {
            known.extend(provider.libraries().await?.all);
        }
        let chosen = ids
            .iter()
            .filter_map(|id| known.iter().find(|library| library.id == *id))
            .cloned()
            .collect();
        provider.choose_libraries(chosen)?;
        self.reopen(slug).await
    }

    async fn choose_identity(&self, slug: &str, id: &str) -> Result<Option<Account>> {
        self.provider(slug)?.choose_identity(id)?;
        self.reopen(slug).await
    }

    pub fn provider(&self, slug: &str) -> Result<Arc<dyn MusicProvider>> {
        held(&self.providers)
            .iter()
            .find(|provider| provider.slug() == slug)
            .cloned()
            .with_context(|| format!("there is no provider {slug}"))
    }

    pub fn signed(&self, slug: &str) -> Result<Arc<Signed>> {
        if let Some(signed) = held(&self.signed).get(slug) {
            return Ok(signed.clone());
        }
        match held(&self.away).contains_key(slug) {
            true => Err(anyhow::anyhow!("the service could not be reached")),
            false => Err(NotSignedIn.into()),
        }
    }

    /// Whether `signed` still is the session of the account `slug`. What an earlier one changed is no
    /// business of whoever signed in since.
    pub fn holds(&self, slug: &str, signed: &Arc<Signed>) -> bool {
        held(&self.signed)
            .get(slug)
            .is_some_and(|held| Arc::ptr_eq(held, signed))
    }

    /// The session of the account `slug`, or nothing when nobody is signed in to it. One that is
    /// out of reach is an error.
    pub fn member(&self, slug: &str) -> Result<Option<Arc<Signed>>> {
        match self.signed(slug) {
            Err(_) if !self.has(slug) => Ok(None),
            answer => answer.map(Some),
        }
    }

    /// The devices of the account `slug`, for one that can play on them in place of Sonora. It has
    /// to be called inside the runtime.
    pub fn network(&self, slug: &str) -> Option<Arc<Network>> {
        if !connect::turns_to_devices(slug) {
            return None;
        }
        let session = self.signed(slug).ok()?.api.connect();
        #[cfg(debug_assertions)]
        let session = connect::rehearsal::slug()
            .map(|_| connect::rehearsal::link())
            .or(session);
        let mut networks = held(&self.networks);
        if let Some(session) = session {
            networks
                .entry(slug.to_owned())
                .or_insert_with(Network::new)
                .attach(session);
        }
        networks.get(slug).cloned()
    }

    /// Gives the account `slug` the devices behind `link`, whatever its session says.
    #[cfg(test)]
    pub fn connect(&self, slug: &str, link: Arc<music::connect::Connect>) {
        held(&self.networks)
            .entry(slug.to_owned())
            .or_insert_with(Network::new)
            .attach(link);
    }

    /// The devices of the account `slug` while it plays on one of them.
    pub fn remote(&self, slug: &str) -> Option<Arc<Network>> {
        held(&self.networks)
            .get(slug)
            .filter(|network| network.chosen().is_some())
            .cloned()
    }

    /// What starts the engine the queue plays the account `slug` with, which is the chosen device's
    /// where there is one. It has to be called inside the runtime.
    pub fn sounding(&self, slug: &str) -> Result<Arc<dyn PlaybackFactory>> {
        if let Some(remote) = self.remote(slug) {
            // A new session of the account brought another way to its devices.
            self.network(slug);
            if let Some(factory) = remote.factory() {
                return Ok(factory);
            }
        }
        self.playback(slug)
    }

    /// What starts an engine of Sonora's own for the account `slug`. For one that is away it only plays downloads,
    /// and it has to be called inside the runtime.
    pub fn playback(&self, slug: &str) -> Result<Arc<dyn PlaybackFactory>> {
        #[cfg(debug_assertions)]
        if connect::rehearsal::slug() == Some(slug) {
            return Ok(Arc::new(connect::rehearsal::Denied));
        }
        let error = match self.signed(slug) {
            Ok(signed) => return Ok(signed.playback.clone()),
            Err(error) => error,
        };
        if !self.is_away(slug) {
            return Err(error);
        }
        let mut offline = held(&self.offline);
        if let Some(factory) = offline.get(slug) {
            return Ok(factory.clone());
        }
        let factory = self.provider(slug)?.offline_playback().ok_or(error)?;
        offline.insert(slug.to_owned(), factory.clone());
        Ok(factory)
    }

    /// Whether anybody is signed in to `slug`, its service out of reach or not.
    pub fn has(&self, slug: &str) -> bool {
        held(&self.signed).contains_key(slug) || self.is_away(slug)
    }

    /// Whether a kept account has no session since the launch.
    pub fn is_away(&self, slug: &str) -> bool {
        held(&self.away).contains_key(slug)
    }

    /// Whose plays the history keeps for whoever is signed in to `slug`, or nothing when nobody is.
    pub fn scope(&self, slug: &str) -> Option<String> {
        let signed = held(&self.signed)
            .get(slug)
            .map(|signed| signed.account.profile.clone());
        let profile = signed.or_else(|| {
            held(&self.away)
                .get(slug)
                .map(|account| account.profile.clone())
        })?;
        Some(history::scope(slug, profile.as_deref()))
    }

    /// Hears of every account that comes, goes or gets a new session.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes.send_modify(|count| *count += 1);
    }

    /// What the lyrics sources are asked for `track` of the account `slug`.
    pub fn lyrics_query(&self, slug: &str, track: &music::Track) -> Result<music::LyricsQuery> {
        let owner = self.provider(slug)?;
        let id = track
            .id
            .as_ref()
            .context("the track has no id")?
            .to_string();
        Ok(crate::lyrics::query(
            track,
            Some(music::TrackKey {
                provider: owner.slug(),
                kind: owner.kind(),
                id,
            }),
        ))
    }

    /// Every lyrics source, with the Spotify account's own among them.
    pub fn lyrics_sources(&self) -> Vec<Arc<dyn LyricsProvider>> {
        crate::lyrics::sources(self.spotify_lyrics.clone())
    }

    pub fn accounts(&self) -> Vec<Account> {
        let providers = self.providers();
        let (signed, away, opening) = (held(&self.signed), held(&self.away), held(&self.opening));
        let of = |slug: &str| match signed.get(slug) {
            Some(signed) => Some(signed.account.clone()),
            None => Some(Account {
                opening: opening.contains(slug),
                ..away.get(slug)?.clone()
            }),
        };
        providers
            .iter()
            .filter_map(|provider| of(provider.slug()))
            .collect()
    }

    /// Keeps a session for later calls and describes it for the app.
    fn adopt(&self, provider: &dyn MusicProvider, session: ProviderSession) -> Account {
        let slug = provider.slug();
        let label = provider
            .account_name()
            .filter(|name| provider.keeps_several() && !name.is_empty());
        let account = Account {
            slug: slug.to_owned(),
            kind: provider.kind().to_owned(),
            service: provider.name().to_owned(),
            name: label.unwrap_or_else(|| session.profile.display_name.clone()),
            avatar: session.profile.avatar.clone(),
            profile: Some(session.profile.id.clone()),
            page: own_page(slug, &session),
            authenticated: session.authenticated,
            away: false,
            opening: false,
            catalog: session.shape.is_catalog(),
            downloads: crate::downloads::offered(
                slug,
                &session.features,
                session.playback.as_ref(),
            ),
        };
        self.remember_account(&account);
        if let Some(history) = self.history.get() {
            history.claim(slug, &session.profile.id);
        }
        let signed = Signed {
            api: session.api,
            playback: session.playback,
            shape: session.shape,
            features: session.features,
            account: account.clone(),
            person: session.profile.display_name,
        };
        held(&self.signed).insert(slug.to_owned(), Arc::new(signed));
        held(&self.away).remove(slug);
        held(&self.opening).remove(slug);
        held(&self.offline).remove(slug);
        self.changed();
        account
    }

    /// How often `slug` was signed out so far.
    fn departed(&self, slug: &str) -> u64 {
        held(&self.departures)
            .get(slug)
            .copied()
            .unwrap_or_default()
    }

    /// Does what [`Self::adopt`] does unless the account was signed out since `departed` was read.
    /// The provider may just have kept a new token for it, so it is signed out once more then.
    fn adopt_unless_left(
        &self,
        provider: &dyn MusicProvider,
        departed: u64,
        session: ProviderSession,
    ) -> Option<Account> {
        // Held to the end, so a sign-out comes either before the session is kept or after it.
        let departures = held(&self.departures);
        if departures.get(provider.slug()).copied().unwrap_or_default() == departed {
            return Some(self.adopt(provider, session));
        }
        drop(departures);
        log::info!("accounts: {} was signed out meanwhile", provider.slug());
        provider.sign_out();
        None
    }

    fn turn(&self, slug: &str) -> Arc<tokio::sync::Mutex<()>> {
        held(&self.turns)
            .entry(slug.to_owned())
            .or_default()
            .clone()
    }

    /// Runs one sign-in to its end. `abandon`, or another sign-in to the same service, stops it at
    /// once, whatever the provider waits for, and it then fails as cancelled.
    pub async fn sign_in(
        &self,
        slug: &str,
        request: SignInRequest,
        prompts: Arc<dyn SignInPrompts>,
    ) -> Result<Account> {
        let provider = self.provider(slug)?;
        let method = match request {
            SignInRequest::Default => SignIn::Default,
            SignInRequest::Anonymous => SignIn::Anonymous,
            SignInRequest::Secret => SignIn::Secret,
            SignInRequest::Credentials {
                server,
                username,
                password,
                name,
            } => SignIn::Credentials {
                server,
                username,
                password,
                name,
            },
        };
        let (sender, input) = unbounded_channel();
        let (stop, stopped) = AbortHandle::new_pair();
        let attempt = Arc::new(Attempt {
            input: sender,
            stop,
        });
        if let Some(former) = held(&self.attempts).insert(slug.to_owned(), attempt.clone()) {
            former.stop.abort();
        }
        let turn = self.turn(slug);
        let _turn = turn.lock().await;
        let departed = self.departed(slug);

        let sink: music::PromptSink = Arc::new(move |asked| prompts.prompt(prompt(asked)));
        let had_one = provider.stored();
        let outcome = Abortable::new(provider.sign_in(method, sink, input), stopped).await;
        let mut attempts = held(&self.attempts);
        if attempts
            .get(slug)
            .is_some_and(|running| Arc::ptr_eq(running, &attempt))
        {
            attempts.remove(slug);
        }
        drop(attempts);
        let session = outcome.unwrap_or_else(|Aborted| {
            // The grant may have been saved just before the listener gave up or signed out.
            if (!had_one || self.departed(slug) != departed) && provider.stored() {
                provider.sign_out();
            }
            Err(SignInFailure(SignInProblem::Cancelled).into())
        });
        match session {
            Ok(session) => {
                log::info!("sign-in: {slug} is through");
                let account = self.adopt_unless_left(provider.as_ref(), departed, session);
                account.ok_or_else(|| SignInFailure(SignInProblem::Cancelled).into())
            }
            Err(error) => {
                log::warn!("sign-in: {slug} did not go through: {error:#}");
                Err(explained(error))
            }
        }
    }

    /// Hands the listener's answer to the sign-in of `slug` that waits for it.
    pub fn answer(&self, slug: &str, input: String) {
        if let Some(attempt) = held(&self.attempts).get(slug) {
            attempt.input.send(input).ok();
        }
    }

    /// Stops the sign-in of `slug` wherever it is, as the desktop app does. What it held, such as
    /// the port a browser is sent back to, is free once the sign-in has returned.
    pub fn abandon(&self, slug: &str) {
        if let Ok(provider) = self.provider(slug) {
            provider.abandon();
        }
        if let Some(attempt) = held(&self.attempts).get(slug) {
            attempt.stop.abort();
        }
    }

    pub fn sign_out(&self, slug: &str) {
        *held(&self.departures).entry(slug.to_owned()).or_default() += 1;
        self.abandon(slug);
        held(&self.signed).remove(slug);
        self.settings.forget(slug);
        held(&self.away).remove(slug);
        held(&self.opening).remove(slug);
        held(&self.offline).remove(slug);
        if let Some(network) = held(&self.networks).remove(slug) {
            network.retire();
        }
        self.changed();
        self.forget_account(slug);
        let mut pool = held(&self.pool);
        pool.tracks.retain(|(owner, _), _| owner != slug);
        pool.order.retain(|(owner, _)| owner != slug);
        drop(pool);
        held(&self.partial).retain(|(owner, _)| owner != slug);
        if let Ok(provider) = self.provider(slug) {
            provider.sign_out();
        }
    }

    /// Something that copies models of `slug` for the app and remembers every track it copies.
    pub fn copier<'a>(&'a self, slug: &'a str) -> Copier<'a> {
        Copier {
            slug,
            seen: RefCell::default(),
            accounts: self,
        }
    }

    pub(crate) fn remember(&self, slug: &str, tracks: Vec<music::Track>) {
        let mut pool = held(&self.pool);
        for track in tracks {
            let Some(id) = track.id.clone() else { continue };
            let key = (slug.to_owned(), id);
            if pool.tracks.insert(key.clone(), Arc::new(track)).is_none() {
                pool.order.push_back(key);
            }
        }
        while pool.order.len() > POOLED {
            if let Some(oldest) = pool.order.pop_front() {
                pool.tracks.remove(&oldest);
            }
        }
    }

    /// The track of `slug` behind each of `ids`, or nothing where the pool forgot it.
    pub fn known_tracks(&self, slug: &str, ids: &[String]) -> Vec<Option<Kept>> {
        let pool = held(&self.pool);
        ids.iter()
            .map(|id| {
                pool.tracks
                    .get(&(slug.to_owned(), TrackId::from(id.as_str())))
                    .cloned()
            })
            .collect()
    }

    /// Notes whether more of a playlist is left than what was read of it last.
    pub fn set_partial(&self, slug: &str, playlist: &str, partial: bool) {
        let key = (slug.to_owned(), playlist.to_owned());
        let mut held = held(&self.partial);
        if partial {
            held.insert(key)
        } else {
            held.remove(&key)
        };
    }

    pub fn is_partial(&self, slug: &str, playlist: &str) -> bool {
        held(&self.partial).contains(&(slug.to_owned(), playlist.to_owned()))
    }

    /// The tracks of `slug` named by `ids`, in that order, leaving out any the pool forgot.
    pub fn pooled(&self, slug: &str, ids: &[String]) -> Vec<music::Track> {
        let pool = held(&self.pool);
        ids.iter()
            .filter_map(|id| {
                pool.tracks
                    .get(&(slug.to_owned(), TrackId::from(id.as_str())))
            })
            .map(|track| track.as_ref().clone())
            .collect()
    }
}

/// The libraries of a server with the chosen ones marked. A chosen one the server has no longer
/// comes last.
fn listed(all: Vec<music::Library>, chosen: &[music::Library], several: bool) -> ServerLibraries {
    let present = all.iter().cloned().map(|library| (library, false));
    let gone = chosen
        .iter()
        .filter(|library| all.iter().all(|other| other.id != library.id))
        .cloned()
        .map(|library| (library, true));
    ServerLibraries {
        all: present
            .chain(gone)
            .map(|(library, missing)| ServerLibrary {
                chosen: chosen.iter().any(|other| other.id == library.id),
                id: library.id,
                name: library.name,
                missing,
            })
            .collect(),
        several,
    }
}

impl From<music::Identity> for Identity {
    fn from(identity: music::Identity) -> Self {
        let music::Identity { account, active } = identity;
        Self {
            id: account.id,
            name: account.name,
            detail: account.detail,
            active,
        }
    }
}

#[uniffi::export]
impl Sonora {
    /// Every sign-in kept on the phone, which `restore` opens.
    pub fn kept_accounts(&self) -> Vec<KeptAccount> {
        self.accounts.kept()
    }

    /// Asks the server of `slug` for its libraries.
    pub async fn server_libraries(&self, slug: String) -> Result<ServerLibraries, CoreError> {
        let accounts = self.accounts.clone();
        self.run(async move { accounts.libraries(&slug).await })
            .await
    }

    /// Limits the account `slug` to some libraries of its server, or to none of them in
    /// particular when `ids` is empty. Everything read from it before is out of date afterwards.
    pub async fn choose_libraries(
        &self,
        slug: String,
        ids: Vec<i64>,
    ) -> Result<Option<Account>, CoreError> {
        let (accounts, chosen) = (self.accounts.clone(), slug.clone());
        let account = self
            .run(async move { accounts.choose_libraries(&chosen, &ids).await })
            .await?;
        self.pages.forget(&slug);
        self.player.send(Command::Adopt(slug));
        Ok(account)
    }

    /// Makes the account `slug` act as another of its `identities`. Everything read from it
    /// before is out of date afterwards.
    pub async fn choose_identity(
        &self,
        slug: String,
        id: String,
    ) -> Result<Option<Account>, CoreError> {
        let (accounts, chosen) = (self.accounts.clone(), slug.clone());
        let before = accounts.before(&slug);
        let account = self
            .run(async move { accounts.choose_identity(&chosen, &id).await })
            .await?;
        self.pages.forget(&slug);
        if account.is_some() {
            self.welcome(&slug, before);
        }
        self.player.send(Command::Adopt(slug));
        Ok(account)
    }
}

/// Names the problem of a failed sign-in where the provider left it to the text of its error, as
/// the desktop does for a lost connection. Subsonic also reports a wrong password only as its
/// API's error 40.
fn explained(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<SignInFailure>().is_some() {
        return error;
    }
    let reason = format!("{error:#}");
    if reason.contains("Subsonic API error 40:") {
        error.context(SignInFailure(SignInProblem::Password))
    } else if music::trouble::offline(&reason) {
        error.context(SignInFailure(SignInProblem::Network))
    } else {
        error
    }
}

/// What a failed sign-in or a session that did not come back ran into.
fn problem(error: &anyhow::Error) -> Option<SignInProblem> {
    error
        .downcast_ref::<SignInFailure>()
        .map(|failure| failure.0)
}

fn method(option: &SignIn) -> SignInMethod {
    match option {
        SignIn::Default | SignIn::Path(_) => SignInMethod::Default,
        SignIn::Anonymous => SignInMethod::Anonymous,
        SignIn::Secret => SignInMethod::Secret,
        SignIn::Credentials { .. } => SignInMethod::Credentials,
    }
}

fn prompt(prompt: music::SignInPrompt) -> SignInPrompt {
    match prompt {
        music::SignInPrompt::Accounts(choices) => SignInPrompt::Accounts {
            kind: match choices.kind {
                music::AccountKind::Session => AccountKind::Session,
                music::AccountKind::Profile => AccountKind::Profile,
                music::AccountKind::Server => AccountKind::Server,
                music::AccountKind::Library => AccountKind::Library,
            },
            choices: choices
                .accounts
                .into_iter()
                .map(|choice| AccountChoice {
                    id: choice.id,
                    name: choice.name,
                    detail: choice.detail,
                })
                .collect(),
        },
        music::SignInPrompt::Code { code, url } => SignInPrompt::Code { code, url },
        music::SignInPrompt::Url(url) => SignInPrompt::Url { url },
        music::SignInPrompt::Window(url) => SignInPrompt::Window { url },
        music::SignInPrompt::Secret => SignInPrompt::Secret,
    }
}
