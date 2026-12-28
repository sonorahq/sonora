//! SoundCloud: sign-in with the browser's session cookies, and everything else over api-v2,
//! the api SoundCloud's own web player uses.

mod api;
mod auth;
mod client;
mod comments;
mod fans;
mod hls;
mod license;
mod links;
mod playback;
mod profiles;
mod segments;
mod transcoding;
mod waveform;
mod wire;

use std::sync::Arc;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use music::features::{
    AccountFollows, ArtistBios, Circles, CollectionRadio, CommentLikes, CommentWriting, Comments,
    FixedCovers, NewReleases, Playcounts, PlaylistArrival, PlaylistCovers, PlaylistOrder,
    PlaylistVisibility, Profiles, Qualities, Radio, Reposts, ServerShares, TrackOpensDetails,
    Waveforms,
};
use music::{
    Arrival, Features, InputSource, MusicProvider, PromptSink, ProviderSession, Shape, SignIn,
    SignInFailure, SignInProblem, SignInPrompt, WebSignIn,
};

pub use auth::CLIENT_ID_ENV;
pub use client::{Challenged, SoundCloudClient};

/// The page the sign-in window opens.
const SIGN_IN_URL: &str = "https://soundcloud.com/signin";
/// Once the cookies land, the window navigates here on its own.
const LANDING: &str = "soundcloud.com";
/// The cookie filter runs on bare domains (see `webview`'s `matches`), so no leading dot.
const COOKIE_DOMAIN: &str = "soundcloud.com";
/// Shows the sign-in form alone, filling the window, rather than the web player's page under it.
const SIGN_IN_STYLE: &str = include_str!("signin.css");

pub struct SoundCloudProvider;

impl SoundCloudProvider {
    pub fn new() -> Self {
        Self
    }

    /// Signs in with pasted or captured cookies and keeps them for the next launch.
    async fn connect(input: &str) -> Result<ProviderSession> {
        let since = auth::sign_outs();
        let cookies = auth::cookies(input)?;
        let credentials = auth::Credentials {
            cookies,
            user: None,
        };
        log::info!(
            "soundcloud: signing in with {} cookies; renews itself: {}, anti-bot cookie: {}",
            credentials.cookies.len(),
            credentials.renewable(),
            credentials.cookies.contains_key(auth::DATADOME),
        );
        let (client, me) = SoundCloudClient::connect(credentials, since)
            .await
            .context("cannot reach soundcloud with that session")?;
        Ok(session(client, wire::profile(&me)))
    }

    async fn restore_stored() -> Result<Option<ProviderSession>> {
        let since = auth::sign_outs();
        let Some(credentials) = auth::load() else {
            return Ok(None);
        };
        match SoundCloudClient::connect(credentials, since).await {
            Ok((client, me)) => Ok(Some(session(client, wire::profile(&me)))),
            Err(error) if music::trouble::offline(&format!("{error:#}")) => Err(error),
            // a refused account ends the session rather than being waited on to come back
            Err(error) if refused(&error) => Err(error),
            Err(error) => {
                log::warn!("soundcloud: the stored session is no longer usable: {error:#}");
                Ok(None)
            }
        }
    }
}

fn session(client: SoundCloudClient, profile: music::UserProfile) -> ProviderSession {
    let api = Arc::new(client.clone());
    ProviderSession {
        profile,
        playback: playback::factory(client),
        shape: Shape::Saved,
        authenticated: true,
        features: Features::default()
            .fact(ArtistBios)
            .with::<dyn Radio>(api.clone())
            .with::<dyn NewReleases>(api.clone())
            .with::<dyn CollectionRadio>(api.clone())
            // a cover can be uploaded, but api-v2 has no call that takes one off
            .with::<dyn PlaylistCovers>(api.clone())
            .fact(FixedCovers)
            .with::<dyn PlaylistOrder>(api.clone())
            .with::<dyn PlaylistVisibility>(api.clone())
            // a link is the item's permalink, which only api-v2 knows
            .with::<dyn ServerShares>(api.clone())
            .with::<dyn Comments>(api.clone())
            .with::<dyn CommentLikes>(api.clone())
            .with::<dyn CommentWriting>(api.clone())
            .with::<dyn Reposts>(api.clone())
            .with::<dyn Waveforms>(api.clone())
            .with::<dyn Profiles>(api.clone())
            .with::<dyn Circles>(api.clone())
            .with::<dyn AccountFollows>(api.clone())
            .fact(Playcounts)
            // a playlist's rows carry no date, and new tracks go to the end
            .fact(PlaylistArrival(Arrival::OldestFirst))
            .fact(wire::BANNER_SHAPE)
            // most uploads came out on no album, and the one a track names is at best a set it
            // was later put on
            .fact(TrackOpensDetails)
            .fact(Qualities(playback::QUALITIES)),
        api,
    }
}

impl Default for SoundCloudProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl MusicProvider for SoundCloudProvider {
    fn name(&self) -> &'static str {
        "SoundCloud"
    }

    fn slug(&self) -> &'static str {
        "soundcloud"
    }

    fn reach(&self) -> Option<String> {
        Some("api-v2.soundcloud.com".to_owned())
    }

    fn link(&self, link: &str) -> Option<music::link::Linked> {
        links::read(link)
    }

    fn sign_in_options(&self) -> Vec<SignIn> {
        vec![SignIn::Secret]
    }

    fn stored(&self) -> bool {
        auth::load().is_some()
    }

    fn public_art(&self) -> bool {
        // artwork lives on i1.sndcdn.com, open to anyone with the url
        true
    }

    fn protected(&self) -> bool {
        // Label releases stream only under Widevine. Where SoundCloud refuses Sonora's module
        // anyway, there is no point in asking the listener to download one.
        !license::REFUSED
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
                Self::connect(&cookies).await
            }
            SignIn::Anonymous => anyhow::bail!("soundcloud has no anonymous sign-in"),
            SignIn::Path(_) => anyhow::bail!("soundcloud does not sign in with a folder path"),
            SignIn::Credentials { .. } => {
                anyhow::bail!("soundcloud does not sign in with a server address")
            }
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
            // DataDome scores api calls against the agent the window presented, so both name one
            // platform and a WebKit engine.
            agent: Some(auth::WINDOW),
            style: Some(SIGN_IN_STYLE),
        })
    }
}

/// Whether SoundCloud refused the session itself, rather than failing to answer.
fn refused(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<SignInFailure>()
            .is_some_and(|failure| failure.0 == SignInProblem::Credentials)
    })
}
