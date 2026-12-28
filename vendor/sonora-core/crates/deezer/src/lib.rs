//! Deezer: sign-in with the browser's `arl` cookie, catalog over the public REST api, and
//! account data and stream urls over the web gateway the official player uses.

mod ai;
mod auth;
mod client;
mod ddex;
mod decrypt;
mod discography;
mod links;
mod playback;
mod plays;
mod profiles;
mod wire;

use std::sync::Arc;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::{
    AccountFollows, AiMarks, Circles, CollectionRadio, Downloads, IsrcLookup, Keeps, NewReleases,
    PlaylistCovers, PlaylistOrder, Profiles, PublicService, Qualities, Radio, ServiceIds,
};
use music::{
    AccountChoice, AccountChoices, AccountKind, Features, InputSource, MusicApi as _,
    MusicProvider, PlaybackFactory, PromptSink, ProviderSession, Shape, SignIn, SignInPrompt,
    WebSignIn,
};

pub use auth::arl;
pub use client::DeezerClient;
pub use decrypt::Striped;

/// A Deezer track downloading and decrypting as it plays.
pub type Stream = sound::stream::Stream<Striped>;

/// The page the sign-in window opens.
const SIGN_IN_URL: &str = "https://www.deezer.com/login";
/// Once the cookies land, the window navigates here on its own.
const LANDING: &str = "www.deezer.com";
/// The cookie filter runs on bare domains (see `webview`'s `matches`), so no leading dot.
const COOKIE_DOMAIN: &str = "deezer.com";
/// What a WebKit engine says about itself; consistent with the webview's actual engine.
const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";

pub struct DeezerProvider;

impl DeezerProvider {
    pub fn new() -> Self {
        Self
    }

    /// A smaller copy of a Deezer cover that still covers `edge` physical pixels, for the
    /// artwork cache. `None` for a url Deezer's image server did not hand out.
    pub fn thumbnail_at(cover: &str, edge: u32) -> Option<String> {
        wire::thumbnail_at(cover, edge)
    }

    /// Signs in with pasted or captured cookies. An account on a family plan asks which of
    /// its profiles to go on as, and the pick is stored with the arl.
    async fn connect(
        arl: &str,
        prompt: &PromptSink,
        input: &mut InputSource,
    ) -> Result<ProviderSession> {
        let arl = auth::arl(arl)?;
        let client = DeezerClient::connect(&arl, None)
            .await
            .context("cannot reach deezer with that session")?;
        let signed_in = client.profile().await?.id;
        let profiles = client.profiles().await?;
        let picked = match profiles.len() {
            0 | 1 => None,
            _ => Some(pick(profiles, prompt, input).await?),
        };
        let profile = picked.filter(|id| *id != signed_in);
        if let Some(id) = &profile {
            client.switch(id).await?;
        }
        let user = client.profile().await?;
        auth::store(&auth::Credentials {
            arl: client.arl().await,
            profile,
        })?;
        Ok(session(client, user))
    }

    async fn restore_stored() -> Result<Option<ProviderSession>> {
        let Some(remembered) = auth::load() else {
            return Ok(None);
        };
        match DeezerClient::connect(&remembered.arl, remembered.profile.as_deref()).await {
            Ok(client) => {
                let profile = client.profile().await?;
                Ok(Some(session(client, profile)))
            }
            Err(error) if music::trouble::offline(&format!("{error:#}")) => Err(error),
            Err(error) => {
                log::warn!("deezer: the stored session is no longer usable: {error:#}");
                Ok(None)
            }
        }
    }
}

fn session(client: DeezerClient, profile: music::UserProfile) -> ProviderSession {
    let api = Arc::new(client.clone());
    let marks = Arc::new(ai::Marks::new(client.clone()));
    ProviderSession {
        profile,
        playback: playback::factory(client),
        shape: Shape::Saved,
        authenticated: true,
        features: Features::default()
            .with::<dyn Radio>(api.clone())
            .with::<dyn NewReleases>(api.clone())
            .with::<dyn CollectionRadio>(api.clone())
            .with::<dyn PlaylistCovers>(api.clone())
            .with::<dyn PlaylistOrder>(api.clone())
            .with::<dyn IsrcLookup>(api.clone())
            .with::<dyn Profiles>(api.clone())
            .with::<dyn Circles>(api.clone())
            .with::<dyn AccountFollows>(api.clone())
            .with::<dyn AiMarks>(marks)
            .fact(Keeps)
            .fact(Downloads)
            .fact(Qualities(client::QUALITIES))
            .fact(PublicService {
                domain: "deezer.com",
                ids: ServiceIds::Page,
            }),
        api,
    }
}

/// Asks which family profile to go on as and answers the picked user id.
async fn pick(
    profiles: Vec<AccountChoice>,
    prompt: &PromptSink,
    input: &mut InputSource,
) -> Result<String> {
    prompt(SignInPrompt::Accounts(AccountChoices {
        kind: AccountKind::Profile,
        accounts: profiles.clone(),
    }));
    let picked = input.recv().await.context("sign-in was cancelled")?;
    let picked = picked.trim();
    profiles
        .into_iter()
        .map(|profile| profile.id)
        .find(|id| id == picked)
        .context("that deezer profile is no longer in the family")
}

impl Default for DeezerProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl MusicProvider for DeezerProvider {
    fn name(&self) -> &'static str {
        "Deezer"
    }

    fn slug(&self) -> &'static str {
        "deezer"
    }

    fn link(&self, link: &str) -> Option<music::link::Linked> {
        links::read(link)
    }

    fn reach(&self) -> Option<String> {
        Some("www.deezer.com".to_owned())
    }

    fn sign_in_options(&self) -> Vec<SignIn> {
        vec![SignIn::Secret]
    }

    fn stored(&self) -> bool {
        auth::load().is_some()
    }

    fn public_art(&self) -> bool {
        // covers live on cdn-images.dzcdn.net, open to anyone with the url
        true
    }

    fn offline_playback(&self) -> Option<Arc<dyn PlaybackFactory>> {
        let remembered = auth::load()?;
        let client = DeezerClient::offline(&remembered.arl)
            .inspect_err(|error| log::warn!("deezer: cannot build an offline client: {error:#}"))
            .ok()?;
        Some(playback::factory(client))
    }

    async fn restore(&self) -> Result<Option<ProviderSession>> {
        Self::restore_stored().await
    }

    async fn sign_in(
        &self,
        method: SignIn,
        prompt: PromptSink,
        mut input: InputSource,
    ) -> Result<ProviderSession> {
        match method {
            SignIn::Secret | SignIn::Default => {
                prompt(SignInPrompt::Secret);
                let cookies = input.recv().await.context("sign-in was cancelled")?;
                Self::connect(&cookies, &prompt, &mut input).await
            }
            SignIn::Anonymous => Err(anyhow::anyhow!("deezer has no anonymous sign-in")),
            SignIn::Path(_) => Err(anyhow::anyhow!(
                "deezer does not sign in with a folder path"
            )),
            SignIn::Credentials { .. } => Err(anyhow::anyhow!(
                "deezer does not sign in with a server address"
            )),
        }
    }

    fn sign_out(&self) {
        auth::forget();
    }

    fn web_sign_in(&self) -> Option<WebSignIn> {
        Some(WebSignIn {
            url: SIGN_IN_URL,
            landing: LANDING,
            domain: COOKIE_DOMAIN,
            proof: auth::PROOF,
            // Deezer's anti-bot rejects the default Firefox agent on the WebKit window the
            // Linux backend drives; the Safari string matches the engine it actually runs.
            agent: Some(AGENT),
            style: None,
        })
    }
}
