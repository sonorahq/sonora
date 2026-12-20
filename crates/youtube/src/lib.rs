//! YouTube Music, through ytmusic: the browser cookie sign-in, the library and catalog, radio,
//! lyrics, and streams fetched with the proof-of-origin token `music::potoken` hands over.

mod accounts;
mod ai;
mod auth;
mod cast;
mod client;
mod comments;
mod credits;
mod genres;
mod googlecast;
mod links;
mod lounge;
mod lyrics;
mod playback;
mod radio;
mod releases;
mod search;
mod segments;
mod sponsorblock;
mod subscriptions;
mod wire;

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::{
    AiMarks, ArtistBios, CollectionRadio, Comments, Downloads, Keeps, NewReleases, PlaylistArrival,
    PlaylistCovers, PlaylistOrder, PlaylistVisibility, PublicService, Qualities, Radio, ServiceIds,
    SkipSegments, SongArrival, SongPages,
};
use music::{
    AccountChoices, AccountKind, Arrival, Features, Identity, InputSource, MusicProvider,
    PlaybackFactory, PromptSink, ProviderSession, RadioSeed, Shape, SignIn, SignInFailure,
    SignInProblem, SignInPrompt, UserProfile, WebSignIn, credentials,
};
use serde::{Deserialize, Serialize};
use ytmusic::YtMusic;

pub use client::YouTubeClient;
pub use lyrics::YouTubeLyrics;

const GUEST_ID: &str = "youtube-guest";
/// Every collection YouTube Music starts a radio from itself.
const RADIO_SEEDS: &[RadioSeed] = &[RadioSeed::Playlist, RadioSeed::Album, RadioSeed::Artist];
/// Google's sign-in page, told to come back to YouTube Music once the account is in: the same url
/// YouTube Music's own Sign in button opens, `www.youtube.com/signin` hop included, so that the
/// second load the sign-in window falls back on runs exactly what that button would.
const SIGN_IN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&passive=true&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";
const LANDING: &str = "music.youtube.com";
const COOKIE_DOMAIN: &str = "youtube.com";
/// How often a signed-in session asks Google for fresh cookies, the cadence of an open YouTube tab.
const ROTATION: Duration = Duration::from_secs(10 * 60);
/// How often the rotation loop looks at the wall clock. A machine that slept past a rotation
/// catches up within this, since a monotonic timer stops while the system is suspended.
const ROTATION_CHECK: Duration = Duration::from_secs(60);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Saved {
    Cookies {
        cookies: String,
        authuser: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_id: Option<String>,
        /// Every account and channel the cookies reach, for the switch in settings. A sign-in
        /// kept before the switch existed learns only the channels of its own Google account,
        /// on its next restore.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        channels: Vec<accounts::Channel>,
    },
    Guest,
}

/// How long a track waits on a minting page that is already attested. Minting there takes
/// milliseconds and the rest is the app's polling, so a track usually starts on a real token.
const WARM_WAIT: Duration = Duration::from_secs(2);
/// How often a track waiting on a warm page looks for its token.
const WARM_POLL: Duration = Duration::from_millis(50);

/// Asks the app for the proof-of-origin token the client needs. Every answer comes out of
/// `music::potoken`. The client waits up to [`WARM_WAIT`] when the app has an attested page open,
/// and never on a page that still has to load.
struct Minter;

#[async_trait]
impl ytmusic::Minter for Minter {
    async fn mint(&self, binding: &str) -> Option<String> {
        if let Some(token) = music::potoken::token(binding) {
            return Some(token);
        }
        if !music::potoken::warm() {
            return None;
        }
        let deadline = std::time::Instant::now() + WARM_WAIT;
        while std::time::Instant::now() < deadline {
            tokio::time::sleep(WARM_POLL).await;
            if let Some(token) = music::potoken::minted(binding) {
                return Some(token);
            }
        }
        None
    }
}

pub struct YouTubeProvider {
    credentials: PathBuf,
    /// The cookie store ytmusic writes back to as Google rotates the session. The pasted
    /// header in the credential file seeds it when it is missing.
    cookies: PathBuf,
    resolved: PathBuf,
    player: PathBuf,
    /// The id this install binds to a cast screen with, kept so a new launch takes over its old
    /// place on the screen rather than leaving it there beside the new one.
    remote: PathBuf,
}

impl YouTubeProvider {
    /// A smaller copy of a YouTube Music cover that still covers `edge` physical pixels, for the
    /// artwork cache. `None` for a url Google's image server did not hand out.
    pub fn thumbnail_at(cover: &str, edge: u32) -> Option<String> {
        wire::thumbnail_at(cover, edge)
    }

    pub fn new() -> Self {
        let account = credentials::dir("youtube");
        let cache = credentials::root().join("youtube");
        Self {
            credentials: account.join(credentials::FILE),
            cookies: account.join("cookies.json"),
            resolved: cache.join("resolved.json"),
            player: cache.join("player.json"),
            remote: cache.join("remote"),
        }
    }

    fn save(&self, saved: &Saved) -> Result<()> {
        save(&self.credentials, saved)
    }

    fn saved(&self) -> Option<Saved> {
        let body = std::fs::read(&self.credentials).ok()?;
        match serde_json::from_slice(&body) {
            Ok(saved) => Some(saved),
            Err(error) => {
                log::warn!("youtube: cannot read the stored credentials: {error}");
                None
            }
        }
    }

    fn cookie_client(&self, cookies: &str, authuser: usize, page_id: Option<&str>) -> Arc<YtMusic> {
        let api = YtMusic::with_cookies(cookies).as_user(authuser);
        let api = match page_id {
            Some(page) => api.as_page(page),
            None => api,
        };
        Arc::new(
            api.persist_cookies(self.cookies.clone())
                .cache_resolutions(self.resolved.clone())
                .cache_player(self.player.clone())
                .mint_po_tokens(Arc::new(Minter)),
        )
    }

    fn guest_client(&self) -> Arc<YtMusic> {
        Arc::new(
            YtMusic::anonymous()
                .cache_player(self.player.clone())
                .mint_po_tokens(Arc::new(Minter)),
        )
    }

    /// A signed-in session over `api`. It starts the loop that keeps the cookies rotated, so it
    /// must be called on the tokio runtime.
    fn authenticated_session(
        &self,
        api: Arc<YtMusic>,
        profile: UserProfile,
        cookies: &str,
    ) -> ProviderSession {
        let since = self.rotated_at().unwrap_or_else(SystemTime::now);
        keep_fresh(Arc::downgrade(&api), since);
        let client = YouTubeClient::new(api.clone())
            .owned_by(profile.display_name.clone())
            .with_remote(cast::start(
                self.remote_id(),
                Some(lounge::Account {
                    cookies: self.cookies.clone(),
                    signed_in: cookies.to_owned(),
                    authuser: api.authuser(),
                }),
            ));
        let client = Arc::new(client);
        ProviderSession {
            profile,
            playback: playback::factory(api),
            shape: Shape::Saved,
            authenticated: true,
            // Your own playlists carry no dates, and add a song at the bottom unless set
            // otherwise.
            features: features(&client)
                .with::<dyn PlaylistCovers>(client.clone())
                .with::<dyn PlaylistOrder>(client.clone())
                .with::<dyn NewReleases>(client.clone())
                .fact(PlaylistArrival(Arrival::OldestFirst)),
            api: client,
        }
    }

    fn guest_session(&self, api: Arc<YtMusic>) -> ProviderSession {
        let client = Arc::new(
            YouTubeClient::new(api.clone()).with_remote(cast::start(self.remote_id(), None)),
        );
        ProviderSession {
            profile: UserProfile {
                id: GUEST_ID.to_string(),
                display_name: "YouTube Music".to_string(),
                avatar: None,
            },
            features: features(&client),
            api: client,
            playback: playback::factory(api),
            shape: Shape::Saved,
            authenticated: false,
        }
    }

    async fn connect(
        &self,
        cookies: &str,
        prompt: &PromptSink,
        input: &mut InputSource,
    ) -> Result<ProviderSession> {
        let cookies = auth::header(cookies)?;

        let found = accounts::list(&cookies).await;
        let account = match found.len() {
            0 => anyhow::bail!("cookies were not accepted; sign in to the browser first"),
            1 => &found[0],
            _ => pick(&found, prompt, input).await?,
        };

        let page_id = account.identity.page_id.clone();
        let profile = wire::profile(account.identity.profile.clone());
        credentials::remove(&self.cookies);
        let api = self.cookie_client(&cookies, account.index, page_id.as_deref());
        let channels = found.iter().map(accounts::Account::channel).collect();
        self.store_cookies(&cookies, account.index, page_id.clone(), channels)?;
        log::debug!(
            "youtube: cookie sign-in succeeded for authuser {} page {page_id:?}",
            account.index
        );
        Ok(self.authenticated_session(api, profile, &cookies))
    }

    fn store_cookies(
        &self,
        cookies: &str,
        authuser: usize,
        page_id: Option<String>,
        channels: Vec<accounts::Channel>,
    ) -> Result<()> {
        self.save(&Saved::Cookies {
            cookies: cookies.to_owned(),
            authuser,
            page_id,
            channels,
        })
        .context("cannot store youtube cookies")
    }

    /// The session the stored cookies still hold, or nothing when YouTube refused them. A
    /// failure that only says the host was unreachable is handed back instead, so a run without
    /// a network never reads as an account that went bad. The kept channels are brought up to
    /// date with what the account switcher lists now.
    async fn restore_cookies(
        &self,
        cookies: &str,
        authuser: usize,
        page_id: Option<&str>,
        channels: Vec<accounts::Channel>,
    ) -> Result<Option<ProviderSession>> {
        let api = self.cookie_client(cookies, authuser, page_id);
        let fresh = self
            .rotated_at()
            .is_some_and(|at| at.elapsed().is_ok_and(|elapsed| elapsed < ROTATION));
        if !fresh && let Err(error) = api.rotate_cookies().await {
            log::warn!("youtube: cannot rotate the stored cookies: {error:#}");
        }
        let (profile, listed) = tokio::join!(api.profile(), api.identities());
        match profile {
            Ok(profile) => {
                log::debug!(
                    "youtube: restored the session for authuser {authuser} page {page_id:?}"
                );
                let listed: Vec<accounts::Channel> = listed
                    .unwrap_or_default()
                    .into_iter()
                    .map(|identity| {
                        accounts::Account {
                            index: authuser,
                            identity,
                        }
                        .channel()
                    })
                    .collect();
                let refreshed = accounts::refresh(channels.clone(), authuser, listed);
                // a sign-out or another channel picked while this restore ran stays as it is
                let unchanged = matches!(
                    self.saved(),
                    Some(Saved::Cookies { authuser: kept, page_id: ref page, .. })
                        if kept == authuser && page.as_deref() == page_id
                );
                if refreshed != channels
                    && unchanged
                    && let Err(error) =
                        self.store_cookies(cookies, authuser, page_id.map(str::to_owned), refreshed)
                {
                    log::warn!("youtube: cannot keep the listed channels: {error:#}");
                }
                Ok(Some(self.authenticated_session(
                    api,
                    wire::profile(profile),
                    cookies,
                )))
            }
            Err(error) if music::trouble::offline(&format!("{error:#}")) => Err(error),
            Err(error) if error.is::<ytmusic::NetworkBlocked>() => {
                Err(error.context(SignInFailure(SignInProblem::Blocked)))
            }
            Err(error) => {
                log::warn!("youtube: the cached cookies are no longer usable: {error:#}");
                Ok(None)
            }
        }
    }

    /// The id this install's remote binds with, made and stored the first time. A screen keeps
    /// a remote listed for a while after it leaves, and a speaker that lists a guest beside the
    /// signed-in user plays nothing, so every launch has to come back as the same remote.
    fn remote_id(&self) -> String {
        if let Ok(id) = std::fs::read_to_string(&self.remote)
            && !id.trim().is_empty()
        {
            return id.trim().to_owned();
        }
        let id = format!("{:032x}", fastrand::u128(..));
        let stored = self
            .remote
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&self.remote, &id));
        if let Err(error) = stored {
            log::warn!("youtube: cannot keep the cast remote id: {error}");
        }
        id
    }

    /// When the cookie store was last written, which is when Google last rotated the session.
    /// Nothing when there is no store yet, as after a fresh sign-in or on an older install.
    fn rotated_at(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.cookies)
            .and_then(|meta| meta.modified())
            .ok()
    }

    /// Records that the user chose to listen as a guest, so the next launch restores that
    /// instead of asking again. The rotating cookie store goes with it, since a guest client
    /// never reads one.
    fn store_guest(&self) {
        credentials::remove(&self.cookies);
        if let Err(error) = self.save(&Saved::Guest) {
            log::warn!("youtube: cannot remember the guest session: {error:#}");
        }
    }
}

/// What a YouTube session offers whether or not it is signed in. Liked music carries no dates,
/// but it lists the latest like first.
fn features(client: &Arc<YouTubeClient>) -> Features {
    Features::default()
        .fact(ArtistBios)
        .with::<dyn Radio>(client.clone())
        .with::<dyn CollectionRadio>(client.clone())
        .with::<dyn PlaylistVisibility>(client.clone())
        .with::<dyn SkipSegments>(client.clone())
        .with::<dyn AiMarks>(Arc::new(ai::Marks::default()))
        .with::<dyn Comments>(client.clone())
        .with::<dyn SongPages>(client.clone())
        .fact(Keeps)
        .fact(Downloads)
        .fact(Qualities(playback::QUALITIES))
        .fact(SongArrival(Arrival::NewestFirst))
        .fact(PublicService {
            domain: "music.youtube.com",
            ids: ServiceIds::YouTube,
        })
}

/// Rotates the session cookies every `ROTATION` of wall-clock time, counted from `since`, for as
/// long as the client lives, the way an open YouTube tab does. The loop ends once the session
/// drops the client.
fn keep_fresh(api: Weak<YtMusic>, since: SystemTime) {
    tokio::spawn(async move {
        let mut rotated = since;
        loop {
            tokio::time::sleep(ROTATION_CHECK).await;
            let Some(api) = api.upgrade() else {
                return;
            };
            if rotated.elapsed().is_ok_and(|elapsed| elapsed < ROTATION) {
                continue;
            }
            match api.rotate_cookies().await {
                Ok(()) => log::debug!("youtube: rotated the session cookies"),
                Err(error) => log::warn!("youtube: cannot rotate the session cookies: {error:#}"),
            }
            rotated = SystemTime::now();
        }
    });
}

fn save(file: &std::path::Path, saved: &Saved) -> Result<()> {
    let body = serde_json::to_vec_pretty(saved).context("cannot encode youtube credentials")?;
    credentials::write(file, &body)
}

async fn pick<'a>(
    found: &'a [accounts::Account],
    prompt: &PromptSink,
    input: &mut InputSource,
) -> Result<&'a accounts::Account> {
    prompt(SignInPrompt::Accounts(AccountChoices {
        kind: AccountKind::Session,
        accounts: found
            .iter()
            .map(|account| account.channel().choice())
            .collect(),
    }));
    let picked = input.recv().await.context("sign-in was cancelled")?;
    found
        .iter()
        .find(|account| account.channel().id() == picked.trim())
        .context("that account is no longer signed in")
}

impl Default for YouTubeProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl MusicProvider for YouTubeProvider {
    fn name(&self) -> &'static str {
        "YouTube Music"
    }

    fn slug(&self) -> &'static str {
        "youtube"
    }

    fn link(&self, link: &str) -> Option<music::link::Linked> {
        links::read(link)
    }

    fn reach(&self) -> Option<String> {
        Some("music.youtube.com".to_owned())
    }

    /// Checks the way ytmusic-rs's own clients go out, which read the environment's proxy and not
    /// the one chosen in Settings, so a chosen proxy that cannot reach YouTube does not keep the
    /// network marked lost while YouTube Music's requests still get through.
    fn network_probe(&self) -> Option<futures::future::BoxFuture<'static, bool>> {
        let host = self.reach()?;
        Some(Box::pin(async move {
            net::reachable_by_environment(&host, 443).await
        }))
    }

    fn public_art(&self) -> bool {
        true
    }

    fn sign_in_options(&self) -> Vec<SignIn> {
        vec![SignIn::Anonymous, SignIn::Secret]
    }

    fn stored(&self) -> bool {
        self.credentials.exists()
    }

    fn stored_guest(&self) -> bool {
        matches!(self.saved(), Some(Saved::Guest))
    }

    fn identities(&self) -> Vec<Identity> {
        let Some(Saved::Cookies {
            authuser,
            page_id,
            channels,
            ..
        }) = self.saved()
        else {
            return Vec::new();
        };
        channels
            .iter()
            .map(|channel| Identity {
                account: channel.choice(),
                active: channel.is(authuser, page_id.as_deref()),
            })
            .collect()
    }

    /// Points the stored cookies at another of their channels. The rotating cookie store stays,
    /// since every channel shares the one Google session.
    fn choose_identity(&self, id: &str) -> Result<()> {
        let Some(Saved::Cookies {
            cookies, channels, ..
        }) = self.saved()
        else {
            anyhow::bail!("no youtube account is stored");
        };
        let channel = channels
            .iter()
            .find(|channel| channel.id() == id)
            .context("that channel is no longer listed")?;
        let (authuser, page_id) = (channel.authuser, channel.page_id.clone());
        self.store_cookies(&cookies, authuser, page_id, channels)
    }

    fn offline_playback(&self) -> Option<Arc<dyn PlaybackFactory>> {
        let api = match self.saved()? {
            Saved::Cookies {
                cookies,
                authuser,
                page_id,
                ..
            } => self.cookie_client(&cookies, authuser, page_id.as_deref()),
            Saved::Guest => self.guest_client(),
        };
        Some(playback::factory(api))
    }

    async fn restore(&self) -> Result<Option<ProviderSession>> {
        match self.saved() {
            Some(Saved::Cookies {
                cookies,
                authuser,
                page_id,
                channels,
            }) => {
                self.restore_cookies(&cookies, authuser, page_id.as_deref(), channels)
                    .await
            }
            Some(Saved::Guest) => {
                log::debug!("youtube: restoring guest session");
                Ok(Some(self.guest_session(self.guest_client())))
            }
            None => Ok(None),
        }
    }

    async fn sign_in(
        &self,
        method: SignIn,
        prompt: music::PromptSink,
        mut input: InputSource,
    ) -> Result<ProviderSession> {
        match method {
            SignIn::Anonymous | SignIn::Default => {
                self.store_guest();
                Ok(self.guest_session(self.guest_client()))
            }
            SignIn::Secret => {
                prompt(SignInPrompt::Secret);
                let cookies = input.recv().await.context("sign-in was cancelled")?;
                self.connect(&cookies, &prompt, &mut input).await
            }
            SignIn::Path(_) => Err(anyhow::anyhow!(
                "youtube does not sign in with a folder path"
            )),
            SignIn::Credentials { .. } => Err(anyhow::anyhow!(
                "youtube does not sign in with a server address"
            )),
        }
    }

    fn sign_out(&self) {
        credentials::remove(&self.credentials);
        credentials::remove(&self.cookies);
    }

    fn web_sign_in(&self) -> Option<WebSignIn> {
        Some(WebSignIn {
            url: SIGN_IN_URL,
            landing: LANDING,
            domain: COOKIE_DOMAIN,
            proof: auth::PROOF,
            agent: None,
            style: None,
        })
    }
}
